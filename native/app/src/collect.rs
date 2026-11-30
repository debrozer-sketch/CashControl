//! Сбор информации о кассе: probe+HW-батчи cc-info, добор-батч и парсеры
//! карточек. Форматы строк — порты питоновских коллекторов
//! (internal/collectors/*, core/info/collectors/*), сверены дословно.

use std::collections::HashMap;

use cc_ssh::SshSession;

#[derive(Debug, Clone)]
pub struct UiRow {
    pub label: String,
    pub value: String,
    pub style: &'static str, // normal | link | muted | warning
}

impl UiRow {
    fn new(label: &str, value: impl Into<String>, style: &'static str) -> Self {
        Self {
            label: label.to_string(),
            value: value.into(),
            style,
        }
    }
}

#[derive(Debug, Default)]
pub struct SessionInfo {
    pub os_type: Option<String>,
    pub cards: Vec<(String, Vec<UiRow>)>,
}

/// usb_id_mapping.json (формат _usb_mapper.py:1-19): device_paths → имя,
/// usb_ids → имя. Отсутствующий файл — пустая карта.
#[derive(Debug, Default)]
pub struct UsbMap {
    by_path: HashMap<String, String>,
    by_id: HashMap<String, String>,
}

pub fn load_usb_map() -> UsbMap {
    let mut map = UsbMap::default();
    let Ok(text) = std::fs::read_to_string(crate::paths::usb_mapping_file()) else {
        return map;
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
        return map;
    };
    let Some(obj) = v.as_object() else { return map };
    for (name, info) in obj {
        let Some(info) = info.as_object() else {
            continue;
        };
        for p in info
            .get("device_paths")
            .and_then(|x| x.as_array())
            .into_iter()
            .flatten()
        {
            if let Some(s) = p.as_str() {
                map.by_path.insert(s.to_string(), name.clone());
            }
        }
        for id in info
            .get("usb_ids")
            .and_then(|x| x.as_array())
            .into_iter()
            .flatten()
        {
            if let Some(s) = id.as_str() {
                map.by_id.insert(s.to_lowercase(), name.clone());
            }
        }
    }
    map
}

// ── Ручной XML-скан: теги с key="…" → value="…" (плоские конфиги Crystal) ──

/// Значение value= у тега, у которого key="wanted".
fn xml_prop(xml: &str, wanted: &str) -> Option<String> {
    let mut i = 0;
    while let Some(rel) = xml[i..].find('<') {
        let tag_start = i + rel;
        let Some(end_rel) = xml[tag_start..].find('>') else {
            break;
        };
        let tag = &xml[tag_start + 1..tag_start + end_rel];
        i = tag_start + end_rel;
        if !tag_contains_key(tag, wanted) {
            continue;
        }
        if let Some(v) = tag_attr(tag, "value") {
            return Some(v);
        }
    }
    None
}

fn tag_contains_key(tag: &str, wanted: &str) -> bool {
    tag_attr(tag, "key").map(|k| k == wanted).unwrap_or(false)
}

/// Значение атрибута name из тега (первое вхождение, кавычки " или ').
fn tag_attr(tag: &str, name: &str) -> Option<String> {
    let needle = format!("{name}=");
    let pos = tag.find(&needle)?;
    let after = tag[pos + needle.len()..].trim_start();
    let quote = after.chars().next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let after = &after[1..];
    let close = after.find(quote)?;
    Some(after[..close].to_string())
}

/// Значения value= у всех тегов с key="port" (scanner-конфиг многопортовый).
fn xml_props_all(xml: &str, wanted: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(rel) = xml[i..].find('<') {
        let tag_start = i + rel;
        let Some(end_rel) = xml[tag_start..].find('>') else {
            break;
        };
        let tag = &xml[tag_start + 1..tag_start + end_rel];
        i = tag_start + end_rel;
        if tag_contains_key(tag, wanted) {
            if let Some(v) = tag_attr(tag, "value") {
                out.push(v);
            }
        }
    }
    out
}

// ── Парсеры строк (форматы — дословно из питоновских коллекторов) ──

/// keyboard.py: localizedName → имя модели («ШК2008-РФ», «QWERTY клавиатура»).
pub fn keyboard_row(xml: &str) -> Option<UiRow> {
    let name = xml_prop(xml, "localizedName")?;
    Some(UiRow::new("Клавиатура", name.trim().to_string(), "normal"))
}

/// customer_display.py: port → «USB (Штрих-Т)» / «COM{n+1} (Штрих-Т)» / raw.
pub fn display_row(xml: &str) -> Option<UiRow> {
    let raw = xml_prop(xml, "port")?.trim().to_string();
    let value = if raw.starts_with("/dev/usbS") || raw.to_lowercase().contains("/usb") {
        "USB (Штрих-Т)".to_string()
    } else if let Some(rest) = raw.strip_prefix("/dev/ttyS") {
        match rest.parse::<u32>() {
            Ok(n) => format!("COM{} (Штрих-Т)", n + 1),
            Err(_) => format!("Штрих-Т ({raw})"),
        }
    } else {
        raw.clone()
    };
    Some(UiRow::new("Дисплей покупателя", value, "normal"))
}

/// fiscal_printer.py: ComProxy.ini physical_port → COM/USB (PIRIT)/USB.
pub fn fr_row(ini: &str) -> Option<UiRow> {
    let raw = ini
        .lines()
        .find(|l| {
            let l = l.trim().to_lowercase();
            l.starts_with("physical_port")
        })?
        .split('=')
        .nth(1)?
        .trim()
        .to_string();
    let value = if let Some(rest) = raw.strip_prefix("/dev/ttyS") {
        rest.parse::<u32>()
            .map(|n| format!("COM{}", n + 1))
            .unwrap_or(raw.clone())
    } else if raw.contains("usbPIRIT") {
        "USB (PIRIT)".to_string()
    } else if raw.starts_with("/dev/usb") || raw.starts_with("/dev/ttyUSB") {
        "USB".to_string()
    } else {
        raw.clone()
    };
    Some(UiRow::new("ФР подключён", value, "normal"))
}

/// bank_terminal.py: pinpad.ini ComPort (+EnableUSB) → «USB (EnableUSB)»/COM{n}.
pub fn pinpad_row(ini: &str) -> Option<UiRow> {
    let mut com_port: Option<String> = None;
    let mut enable_usb = false;
    for line in ini.lines() {
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let k = k.trim();
        let v = v.trim();
        if k == "ComPort" {
            com_port = Some(v.to_string());
        } else if k == "EnableUSB" && v == "1" {
            enable_usb = true;
        }
    }
    let com_port = com_port?;
    let value = if com_port == "86" && enable_usb {
        "USB (EnableUSB)".to_string()
    } else {
        match com_port.parse::<u32>() {
            Ok(n) => format!("COM{n}"),
            Err(_) => format!("COM{com_port}"),
        }
    };
    Some(UiRow::new("Банк", value, "normal"))
}

/// loymax.py: loymax.login=… из loymax.properties.
pub fn loymax_row(props: &str) -> Option<UiRow> {
    let value = props
        .lines()
        .find_map(|l| l.trim().strip_prefix("loymax.login="))?
        .trim()
        .to_string();
    if value.is_empty() {
        return None;
    }
    Some(UiRow::new("Loymax", value, "normal"))
}

/// qrid.py: cashLinkQrId из bank-gazprom_sbp-config.xml; пустой → muted
/// «cashLinkQrId пустой».
pub fn qrid_row(xml: &str) -> Option<UiRow> {
    let value = xml_prop(xml, "cashLinkQrId")
        .or_else(|| tag_attr_first(xml, "cashLinkQrId"))
        .unwrap_or_default();
    if value.trim().is_empty() {
        return Some(UiRow::new(
            "QRID (Газпром СБП)",
            "cashLinkQrId пустой",
            "muted",
        ));
    }
    Some(UiRow::new(
        "QRID (Газпром СБП)",
        value.trim().to_string(),
        "normal",
    ))
}

fn tag_attr_first(xml: &str, name: &str) -> Option<String> {
    let mut i = 0;
    while let Some(rel) = xml[i..].find('<') {
        let tag_start = i + rel;
        let Some(end_rel) = xml[tag_start..].find('>') else {
            break;
        };
        let tag = &xml[tag_start + 1..tag_start + end_rel];
        i = tag_start + end_rel;
        if let Some(v) = tag_attr(tag, name) {
            return Some(v);
        }
    }
    None
}

/// dns_info.py: nameserver-строки /etc/resolv.conf через «, ».
pub fn dns_servers(conf: &str) -> Vec<String> {
    conf.lines()
        .filter_map(|l| l.trim().strip_prefix("nameserver "))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

/// barcode_scanner.py: порты из scanner-XML; имя — usb_id_mapping по
/// device_paths, фолбэк ttyS{n}→COM{n+1}, ttyUSB{n}→USB{n}; статус
/// подключения — usb-ids из HW-батча. Формат хвоста — как в рендере
/// внутренней секции («— подключено»/«— отключено»).
pub fn scanner_rows(xml: &str, map: &UsbMap, found_ids: &[String]) -> Vec<UiRow> {
    let ports = xml_props_all(xml, "port");
    let multi = ports.len() > 1;
    let mut rows = Vec::new();
    for (i, port) in ports.into_iter().enumerate() {
        let (name, usb_ids) = lookup(&port, map);
        let connected = match &usb_ids {
            Some(ids) => ids.iter().any(|id| found_ids.contains(id)),
            None => false,
        };
        let mut value = name;
        if usb_ids.is_some() {
            value.push_str(if connected {
                " — подключено"
            } else {
                " — отключено"
            });
        }
        let label = if multi {
            format!("Сканер N{}", i + 1)
        } else {
            "Сканер".to_string()
        };
        rows.push(UiRow::new(&label, value, "link"));
    }
    rows
}

/// lookup_device_by_path (_usb_mapper.py): device_paths → имя; фолбэк
/// /dev/ttyS{n} → COM{n+1}, /dev/ttyUSB{n} → USB{n}, иначе сырой путь.
/// Второй элемент — usb_ids устройства (для проверки подключения).
fn lookup(port: &str, map: &UsbMap) -> (String, Option<Vec<String>>) {
    if let Some(name) = map.by_path.get(port) {
        let ids: Vec<String> = map
            .by_id
            .iter()
            .filter(|(_, n)| *n == name)
            .map(|(id, _)| id.clone())
            .collect();
        return (name.clone(), Some(ids));
    }
    if let Some(rest) = port.strip_prefix("/dev/ttyS") {
        if let Ok(n) = rest.parse::<u32>() {
            return (format!("COM{}", n + 1), None);
        }
    }
    if let Some(rest) = port.strip_prefix("/dev/ttyUSB") {
        if let Ok(n) = rest.parse::<u32>() {
            return (format!("USB{n}"), None);
        }
    }
    (port.to_string(), None)
}

// ── Добор-батч: маркеры ===CC4APP:<key>=== (по образцу batch.rs) ──

const APP_PREFIX: &str = "===CC4APP:";
const APP_END: &str = "===CC4APP:END===";

pub fn extras_script() -> String {
    let base = "/home/tc/storage/crystal-cash";
    let mut s = String::new();
    let mut section = |key: &str, cmd: &str| {
        s.push_str(&format!("echo \"\"\necho {APP_PREFIX}{key}===\n{cmd}\n"));
    };
    section(
        "modules",
        &format!("cat {base}/config/register-modules.xml 2>/dev/null"),
    );
    for base_path in [
        "/home/tc/storage/crystal-cash",
        "/opt/tce/storage/crystal-cash",
    ] {
        section(
            "pinpad",
            &format!("cat {base_path}/banks/sberbank/linux/pinpad.ini 2>/dev/null"),
        );
    }
    section(
        "loymax",
        &format!("cat {base}/config/plugins/loymax.properties 2>/dev/null"),
    );
    section(
        "qrid",
        &format!("cat {base}/config/plugins/bank-gazprom_sbp-config.xml 2>/dev/null"),
    );
    section(
        "fr",
        "cat /home/tc/storage/comproxy/ComProxy.ini 2>/dev/null",
    );
    section("dns", "cat /etc/resolv.conf 2>/dev/null");
    s.push_str("echo \"\"\nexit 0\n");
    s
}

/// Целевые значения DNS в базе (паритет DNSFix.TARGET_VALUES из fixer.py).
/// Источник истины для регистрации DNS — база catalog; /etc/resolv.conf
/// udev переписывает при перезагрузке.
pub const DNS_TARGETS: [(&str, &str); 2] = [("DNS1", "77.88.8.8"), ("DNS2", "192.168.0.254")];
const PUBLIC_DNS: &str = "8.8.8.8";

/// Значения DNS-ключей из catalog: значения либо причина отказа целиком.
pub struct DnsDb {
    pub values: [String; 2],
    pub error: Option<String>,
}

/// Чтение DNS1/DNS2 из catalog через psql (порт _read_db из dns_info.py).
/// «Ключа нет в таблице» — пустое значение, не ошибка; любой другой сбой
/// psql — причина целиком, частичные данные не отдаём.
pub async fn read_dns_db(ssh: &SshSession) -> DnsDb {
    let mut values = [String::new(), String::new()];
    for (i, (key, _)) in DNS_TARGETS.iter().enumerate() {
        let Ok(cmd) = crate::psql::build_read_command(key) else {
            return DnsDb {
                values: [String::new(), String::new()],
                error: Some(format!("команда psql для {key} не собрана")),
            };
        };
        let out = match ssh.exec(&cmd, Some(Duration::from_secs(10))).await {
            Ok(r) => crate::psql::ExecOut {
                exit_code: r.exit_code,
                stdout: String::from_utf8_lossy(&r.stdout).into_owned(),
                stderr: String::from_utf8_lossy(&r.stderr).into_owned(),
            },
            Err(e) => {
                return DnsDb {
                    values: [String::new(), String::new()],
                    error: Some(e.to_string()),
                };
            }
        };
        match crate::psql::interpret(&out, key) {
            Ok(v) => values[i] = v,
            Err(e) if e == format!("{key} не найден") => values[i] = String::new(),
            Err(e) => {
                return DnsDb {
                    values: [String::new(), String::new()],
                    error: Some(e),
                };
            }
        }
    }
    DnsDb {
        values,
        error: None,
    }
}

/// Строка DNS для карточки «Прочее» с проверкой по базе (порт DnsCheck).
/// База верна → обычная строка; расхождение → warning-fix с кнопкой
/// «Исправить»; база недоступна → проверки по resolv.conf (8.8.8.8/пусто).
pub fn dns_check_row(conf: &str, db: &DnsDb) -> UiRow {
    let servers = dns_servers(conf);
    if db.error.is_none() {
        let all_match = DNS_TARGETS
            .iter()
            .enumerate()
            .all(|(i, (_, want))| db.values[i] == *want);
        if all_match {
            return UiRow::new("DNS", servers.join(", "), "normal");
        }
        // База не в целевом состоянии: результат предсказуем (перезагрузка
        // вернёт 8.8.8.8), поэтому дублируем факты без анализа resolv.
        let mut wrong: Vec<String> = vec![];
        if servers.iter().any(|s| s == PUBLIC_DNS) {
            wrong.push(PUBLIC_DNS.to_string());
        }
        let mut missing = false;
        for (i, (_, want)) in DNS_TARGETS.iter().enumerate() {
            let v = &db.values[i];
            if !v.is_empty() && v != want && !wrong.contains(v) {
                wrong.push(v.clone());
            }
            if v.is_empty() {
                missing = true;
            }
        }
        let mut parts: Vec<String> = vec![];
        if !wrong.is_empty() {
            parts.push(format!("Некорректный DNS {}", wrong.join(", ")));
        }
        if missing {
            parts.push("в БД записи нет".to_string());
        }
        return UiRow::new("DNS", parts.join(", "), "warning-fix");
    }
    // База недоступна (пgresql нет, psql нет, SSH умер) — проверяем
    // фактический resolv.conf, это единственный источник.
    if servers.is_empty() {
        return UiRow::new("DNS", "Серверы DNS не заданы", "error");
    }
    if servers.iter().any(|s| s == PUBLIC_DNS) {
        return UiRow::new(
            "DNS",
            format!("Используется {PUBLIC_DNS}, нужно перенастроить"),
            "warning",
        );
    }
    UiRow::new("DNS", servers.join(", "), "normal")
}

/// Разрез вывода добор-батча: key → содержимое секции (пустые отброшены).
pub fn parse_extras(stdout: &str) -> HashMap<String, String> {
    let mut out: HashMap<String, String> = HashMap::new();
    let mut current: Option<String> = None;
    for line in stdout.lines() {
        if let Some(rest) = line.strip_prefix(APP_PREFIX) {
            let key = rest.trim_end_matches('=').to_string();
            current = Some(key);
        } else if line.trim() == APP_END || line.trim().ends_with("===CC4APP:END===") {
            current = None;
        } else if let Some(key) = &current {
            let entry = out.entry(key.clone()).or_default();
            if !entry.is_empty() {
                entry.push('\n');
            }
            entry.push_str(line);
        }
    }
    out.retain(|_, v| !v.trim().is_empty());
    out
}

// ── Сбор: три execute → SessionInfo ──

use std::time::Duration;

async fn run(ssh: &SshSession, script: &str) -> String {
    match ssh.exec(script, Some(Duration::from_secs(10))).await {
        Ok(r) if r.exit_code == 0 => String::from_utf8_lossy(&r.stdout).into_owned(),
        Ok(r) => String::from_utf8_lossy(&r.stdout).into_owned(),
        Err(_) => String::new(),
    }
}

pub async fn collect_all(ssh: &SshSession, usb: &UsbMap) -> SessionInfo {
    let probe_out = run(ssh, &cc_info::probe::script()).await;
    let probe = cc_info::probe::parse(&probe_out);
    let hw = cc_info::batch::parse_sections(&run(ssh, &cc_info::batch::hw_script()).await);
    let extras = parse_extras(&run(ssh, &extras_script()).await);

    let found_ids: Vec<String> = hw
        .get("usb")
        .map(|s| {
            s.lines()
                .map(str::trim)
                .filter(|l| l.contains(':'))
                .map(str::to_lowercase)
                .collect()
        })
        .unwrap_or_default();

    let modules_xml = extras.get("modules").map(String::as_str).unwrap_or("");
    let cash_type = crate::registry::resolve_cash_type(modules_xml);

    let mut kassa = vec![UiRow::new(
        "Тип кассы",
        cash_type.unwrap_or("unknown"),
        "normal",
    )];
    if let Some(v) = crate::registry::extract_sw_version(modules_xml) {
        kassa.push(UiRow::new("Версия ПО", v, "normal"));
    }
    if let Some(m) = &probe.cpu_model {
        kassa.push(UiRow::new("Процессор", m.clone(), "normal"));
    }
    match (&probe.os_type, &probe.os_version) {
        (Some(t), Some(v)) => {
            kassa.push(UiRow::new("ОС", format!("{t} {v}"), "normal"));
        }
        (Some(t), None) => kassa.push(UiRow::new("ОС", t.clone(), "normal")),
        _ => {}
    }

    let mut hw_rows = Vec::new();
    if let Some(xml) = extras.get("fr") {
        if let Some(r) = fr_row(xml) {
            hw_rows.push(r);
        }
    }
    if let Some(xml) = hw.get("display") {
        if let Some(r) = display_row(xml) {
            hw_rows.push(r);
        }
    }
    if let Some(xml) = hw.get("keyboard") {
        if let Some(r) = keyboard_row(xml) {
            hw_rows.push(r);
        }
    }
    if let Some(ini) = extras.get("pinpad") {
        if let Some(r) = pinpad_row(ini) {
            hw_rows.push(r);
        }
    }
    if let Some(xml) = hw.get("scanner") {
        hw_rows.extend(scanner_rows(xml, usb, &found_ids));
    }

    let mut other = Vec::new();
    if let Some(conf) = extras.get("dns") {
        let db = read_dns_db(ssh).await;
        other.push(dns_check_row(conf, &db));
    }
    if let Some(props) = extras.get("loymax") {
        if let Some(r) = loymax_row(props) {
            other.push(r);
        }
    }
    if let Some(xml) = extras.get("qrid") {
        if let Some(r) = qrid_row(xml) {
            other.push(r);
        }
    }

    SessionInfo {
        os_type: probe.os_type.clone(),
        cards: vec![
            ("Касса".to_string(), kassa),
            ("Оборудование".to_string(), hw_rows),
            ("Прочее".to_string(), other),
        ],
    }
}

// ── Тесты парсеров (без сети) ──

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_keyboard_row() {
        let xml =
            r#"<settings><property key="localizedName" value="QWERTY клавиатура"/></settings>"#;
        let r = keyboard_row(xml).unwrap();
        assert_eq!(r.value, "QWERTY клавиатура");
        assert_eq!(r.label, "Клавиатура");
    }

    #[test]
    fn test_display_row_com() {
        let xml = r#"<property key="port" value="/dev/ttyS1"/>"#;
        assert_eq!(display_row(xml).unwrap().value, "COM2 (Штрих-Т)");
    }

    #[test]
    fn test_display_row_usb() {
        let xml = r#"<property key="port" value="/dev/usbSV0001P0002"/>"#;
        assert_eq!(display_row(xml).unwrap().value, "USB (Штрих-Т)");
    }

    #[test]
    fn test_fr_row() {
        let ini = "[main]\nphysical_port = /dev/ttyS0\n";
        assert_eq!(fr_row(ini).unwrap().value, "COM1");
        let ini2 = "physical_port=/dev/usbPIRIT1\n";
        assert_eq!(fr_row(ini2).unwrap().value, "USB (PIRIT)");
    }

    #[test]
    fn test_pinpad_row_usb_and_com() {
        assert_eq!(
            pinpad_row("ComPort=86\nEnableUSB=1\n").unwrap().value,
            "USB (EnableUSB)"
        );
        assert_eq!(pinpad_row("ComPort=9\n").unwrap().value, "COM9");
    }

    #[test]
    fn test_loymax_row() {
        assert_eq!(
            loymax_row("# comment\nloymax.login=setkya0021005\n")
                .unwrap()
                .value,
            "setkya0021005"
        );
        assert!(loymax_row("other=1\n").is_none());
    }

    #[test]
    fn test_qrid_row_empty_and_filled() {
        assert_eq!(
            qrid_row(r#"<property key="cashLinkQrId" value=""/>"#)
                .unwrap()
                .value,
            "cashLinkQrId пустой"
        );
        assert_eq!(
            qrid_row(r#"<property key="cashLinkQrId" value="12345"/>"#)
                .unwrap()
                .value,
            "12345"
        );
    }

    #[test]
    fn test_dns_row() {
        let conf = "nameserver 172.18.0.202\nnameserver 77.88.8.8\n";
        assert_eq!(dns_servers(conf).join(", "), "172.18.0.202, 77.88.8.8");
    }

    #[test]
    fn test_dns_check_row() {
        let conf = "nameserver 172.18.0.202\nnameserver 77.88.8.8\n";
        // база в целевом состоянии — обычная строка
        let ok = DnsDb {
            values: ["77.88.8.8".into(), "192.168.0.254".into()],
            error: None,
        };
        let r = dns_check_row(conf, &ok);
        assert_eq!(
            (r.value.as_str(), r.style),
            ("172.18.0.202, 77.88.8.8", "normal")
        );
        // в базе 8.8.8.8 и пустой DNS2 — warning-fix с кнопкой
        let bad = DnsDb {
            values: ["8.8.8.8".into(), String::new()],
            error: None,
        };
        let r = dns_check_row(conf, &bad);
        assert_eq!(r.style, "warning-fix");
        assert_eq!(r.value, "Некорректный DNS 8.8.8.8, в БД записи нет");
        // чужой сервер в базе — он и в тексте
        let other = DnsDb {
            values: ["1.2.3.4".into(), "192.168.0.254".into()],
            error: None,
        };
        let r = dns_check_row(conf, &other);
        assert_eq!(r.value, "Некорректный DNS 1.2.3.4");
        // база недоступна: фолбэк на resolv — 8.8.8.8 → warning
        let err = DnsDb {
            values: [String::new(), String::new()],
            error: Some("psql не найден".into()),
        };
        let r = dns_check_row("nameserver 8.8.8.8", &err);
        assert_eq!(
            (r.value.as_str(), r.style),
            ("Используется 8.8.8.8, нужно перенастроить", "warning")
        );
        // база недоступна и resolv пуст → error
        let r = dns_check_row("", &err);
        assert_eq!(
            (r.value.as_str(), r.style),
            ("Серверы DNS не заданы", "error")
        );
        // база недоступна, resolv нормальный → normal
        let r = dns_check_row(conf, &err);
        assert_eq!(r.style, "normal");
    }

    #[test]
    fn test_scanner_rows_via_map() {
        let xml = r#"<property key="port" value="/dev/usbSV05e0P1701"/>"#;
        let mut map = UsbMap::default();
        map.by_path.insert(
            "/dev/usbSV05e0P1701".into(),
            "Zebra DS2208/DS9308 COM".into(),
        );
        map.by_id
            .insert("05e0:1701".into(), "Zebra DS2208/DS9308 COM".into());
        let found = vec!["05e0:1701".to_string()];
        let rows = scanner_rows(xml, &map, &found);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].value, "Zebra DS2208/DS9308 COM — подключено");
        assert_eq!(rows[0].style, "link");
    }

    #[test]
    fn test_scanner_fallback_tty() {
        let xml = r#"<property key="port" value="/dev/ttyS2"/>"#;
        let rows = scanner_rows(xml, &UsbMap::default(), &[]);
        assert_eq!(rows[0].value, "COM3");
    }

    #[test]
    fn test_extras_roundtrip() {
        let out = "===CC4APP:modules===\n<modules/>\n===CC4APP:END===\n\n===CC4APP:dns===\nnameserver 1.1.1.1\n===CC4APP:END===\n";
        let m = parse_extras(out);
        assert_eq!(m.get("modules").unwrap(), "<modules/>");
        assert_eq!(m.get("dns").unwrap(), "nameserver 1.1.1.1");
        assert!(!m.contains_key("loymax"));
    }

    #[test]
    fn test_extras_script_has_markers() {
        let s = extras_script();
        assert!(s.contains("===CC4APP:modules==="));
        assert!(s.contains("register-modules.xml"));
        assert!(s.contains("pinpad.ini"));
        assert!(s.contains("ComProxy.ini"));
        assert!(s.contains("resolv.conf"));
        assert!(s.trim_end().ends_with("exit 0"));
    }
}
