use cc_ssh::SshSession;
use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use serde::Serialize;

#[cfg(not(feature = "public"))]
use super::commands::resolve_cash_type_dynamic;
use super::ssh_pool::connect_ssh;
use super::{append_app_log};
#[cfg(not(feature = "public"))]
use super::timestamp_label_utc;
use super::{CashInfoResponse, UiRowDto, UiSectionDto};

#[derive(serde::Deserialize, Default, Clone)]
#[serde(default)]
pub struct CustomCollectorMeta {
    pub id: String,
    pub section: String,
    pub order: i32,
    pub cash_types: Vec<String>,
}


#[derive(serde::Deserialize, Default, Clone)]
#[serde(default)]
pub struct CustomFieldDef {
    pub key: String,
    pub label: String,
    pub command: String,
    pub fallback: String,
    pub hide_if_empty: bool,
    pub hidden: bool,
    pub cash_types: Vec<String>,
    pub map: std::collections::HashMap<String, String>,
}

#[derive(serde::Deserialize, Default, Clone)]
#[serde(default)]
pub struct CustomRuleDef {
    pub key: String,
    pub op: String,
    pub value: String,
    pub target_section: String,
    pub label: String,
    pub message: String,
    pub severity: String,
    pub fix_label: String,
    pub fix_command: String,
    pub fix_confirm: bool,
    pub cash_types: Vec<String>,
}

#[derive(serde::Deserialize, Default, Clone)]
#[serde(default)]
struct CustomCollectorFile {
    collector: CustomCollectorMeta,
    fields: Vec<CustomFieldDef>,
    rules: Vec<CustomRuleDef>,
        rule: Vec<CustomRuleDef>,
}

#[derive(serde::Deserialize, Default, Clone)]
#[serde(default)]
pub struct CustomCollectorFileDebug {
    pub collector: CustomCollectorMeta,
    pub fields: Vec<CustomFieldDef>,
    pub rules: Vec<CustomRuleDef>,
    pub rule: Vec<CustomRuleDef>,
}

fn load_custom_collector_files(app_root: &Path) -> Vec<(String, CustomCollectorFile)> {
    let dir = app_root.join("collectors");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("toml") {
            continue;
        }
        if path
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.starts_with('_'))
            .unwrap_or(false)
        {
            continue;
        }
        let fname = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(parsed) = toml::from_str::<CustomCollectorFile>(&raw) else {
            continue;
        };
                if parsed.collector.id.trim().is_empty() {
            continue;
        }
        out.push((fname, parsed));
    }
    out.sort_by(|a, b| {
        a.1.collector
            .order
            .cmp(&b.1.collector.order)
            .then(a.0.cmp(&b.0))
    });
    out
}

fn custom_eval_rule_op(actual: &str, op: &str, expected: &str) -> bool {
    let a = actual.trim();
    let e = expected.trim();
    match op.trim() {
        "==" => a == e,
        "!=" => a != e,
        "contains" => a.contains(e),
        "not_contains" => !a.contains(e),
        "starts_with" => a.starts_with(e),
        "ends_with" => a.ends_with(e),
        "empty" | "is_null" => a.is_empty() || a == "—",
        "not_empty" | "not_null" => !a.is_empty() && a != "—",
        ">" => a
            .parse::<f64>()
            .ok()
            .zip(e.parse::<f64>().ok())
            .map(|(x, y)| x > y)
            .unwrap_or(false),
        "<" => a
            .parse::<f64>()
            .ok()
            .zip(e.parse::<f64>().ok())
            .map(|(x, y)| x < y)
            .unwrap_or(false),
        ">=" => a
            .parse::<f64>()
            .ok()
            .zip(e.parse::<f64>().ok())
            .map(|(x, y)| x >= y)
            .unwrap_or(false),
        "<=" => a
            .parse::<f64>()
            .ok()
            .zip(e.parse::<f64>().ok())
            .map(|(x, y)| x <= y)
            .unwrap_or(false),
        _ => false,
    }
}

fn extract_sw_version(modules_xml: &str) -> Option<String> {
    let open = modules_xml.find('<')?;
    let end = modules_xml[open..].find('>')? + open;
    let tag = &modules_xml[open + 1..end];
    let pos = tag.find("productVersion")?;
    let after = &tag[pos + "productVersion".len()..];
    let eq = after.find('=')?;
    let after = after[eq + 1..].trim_start();
    let quote = after.chars().next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let after = &after[1..];
    let close = after.find(quote)?;
    let ver = after[..close].trim();
    if ver.is_empty() { None } else { Some(ver.to_string()) }
}

pub async fn collect_cash_info(ip: &str, app_root: &Path, data_dir: &Path) -> CashInfoResponse {
    let session = match connect_ssh(ip, data_dir).await {
        Ok(s) => s,
        Err(err) => {
            return CashInfoResponse {
                online: false,
                status_text: err.clone(),
                sections: vec![UiSectionDto {
                    title: "Подключение".into(),
                    rows: vec![UiRowDto {
                        k: "Ошибка".into(),
                        v: err,
                        cls: "warning".into(),
                        fix: None,
                        alias_key: None,
                        fix_label: None,
                        fix_confirm: None,
                    }],
                }],
            };
        }
    };

        #[cfg(not(feature = "public"))]
    let (mod_part, cash_type) = {
        let mod_res = session
            .exec(
                "cat /home/tc/storage/crystal-cash/config/register-modules.xml 2>/dev/null",
                Some(Duration::from_secs(10)),
            )
            .await;
        let mod_part = mod_res
            .as_ref()
            .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
            .unwrap_or_default();
        let ct = resolve_cash_type_dynamic(app_root, &mod_part);
        (mod_part, ct)
    };
    #[cfg(feature = "public")]
    let (mod_part, cash_type) = (String::new(), "unknown".to_string());
    let used_pw = session
        .successful_password_async()
        .await
        .unwrap_or_default();

    let engine_sections =
        collect_custom_collectors(&session, ip, &cash_type, &used_pw, app_root).await;
    session.disconnect().await;

    let mut kassa_rows = vec![
        UiRowDto {
            k: "IP".into(),
            v: ip.to_string(),
            cls: String::new(),
            fix: None,
            alias_key: None,
            fix_label: None,
            fix_confirm: None,
        },
        UiRowDto {
            k: "Тип кассы".into(),
            v: cash_type.clone(),
            cls: String::new(),
            fix: None,
            alias_key: None,
            fix_label: None,
            fix_confirm: None,
        },
    ];
    if let Some(ver) = extract_sw_version(&mod_part) {
        kassa_rows.push(UiRowDto {
            k: "Версия ПО".into(),
            v: ver,
            cls: String::new(),
            fix: None,
            alias_key: None,
            fix_label: None,
            fix_confirm: None,
        });
    }

    let mut sections: Vec<UiSectionDto> = Vec::new();
    let mut problems: Vec<UiRowDto> = Vec::new();
    for sec in engine_sections {
        match sec.title.as_str() {
            "Касса" => kassa_rows.extend(sec.rows),
            "Оборудование" => {
                let mut rows = sec.rows;
                if rows.is_empty() {
                    rows.push(UiRowDto {
                        k: "Оборудование".into(),
                        v: "нет данных".into(),
                        cls: "muted".into(),
                        fix: None,
                        alias_key: None,
                        fix_label: None,
                        fix_confirm: None,
                    });
                }
                sections.push(UiSectionDto {
                    title: "Оборудование".into(),
                    rows,
                });
            }
            "Проблемы" => problems = sec.rows,
            other => sections.push(UiSectionDto {
                title: other.to_string(),
                rows: sec.rows,
            }),
        }
    }
    sections.insert(0, UiSectionDto { title: "Касса".into(), rows: kassa_rows });
    if !problems.is_empty() {
        sections.push(UiSectionDto { title: "Проблемы".into(), rows: problems });
    }

    CashInfoResponse {
        online: true,
        status_text: format!("{ip}: данные обновлены"),
        sections,
    }
}

pub async fn collect_custom_collectors(
    session: &SshSession,
    ip: &str,
    cash_type: &str,
    used_pw: &str,
    app_root: &Path,
) -> Vec<UiSectionDto> {
    let custom_files = load_custom_collector_files(app_root);
    let mut custom_raw: HashMap<String, String> = HashMap::new();
    let mut batch_fields: Vec<(&CustomFieldDef, String)> = Vec::new();
    for (fname, file) in &custom_files {
        if !file.collector.cash_types.is_empty()
            && !file
                .collector
                .cash_types
                .iter()
                .any(|t| t.trim() == cash_type)
        {
            continue;
        }
        for field in &file.fields {
            if field.command.trim().is_empty() {
                continue;
            }
            if !field.cash_types.is_empty()
                && !field.cash_types.iter().any(|t| t.trim() == cash_type)
            {
                continue;
            }
            batch_fields.push((field, fname.clone()));
        }
    }
    if !batch_fields.is_empty() {
        let mut script = String::new();
        for (i, (field, _)) in batch_fields.iter().enumerate() {
            script.push_str(&format!(
                "echo '===CC_F_{i}==='; ( {} ) 2>/dev/null\n",
                field.command.trim()
            ));
        }
        if let Ok(out) = session.exec(&script, Some(Duration::from_secs(20))).await {
            let text = String::from_utf8_lossy(&out.stdout).to_string();
            for (i, (field, _)) in batch_fields.iter().enumerate() {
                let marker = format!("===CC_F_{i}===");
                let next_marker = format!("===CC_F_{}===", i + 1);
                let chunk = match text.find(&marker) {
                    Some(pos) => {
                        let rest = &text[pos + marker.len()..];
                        match rest.find(&next_marker) {
                            Some(end) => rest[..end].to_string(),
                            None => rest.to_string(),
                        }
                    }
                    None => String::new(),
                };
                                                                let mut lines_out: Vec<String> = Vec::new();
                for line in chunk.lines() {
                    let t = line.trim();
                    if t.is_empty() {
                        continue;
                    }
                    if lines_out.last().map(String::as_str) == Some(t) {
                        continue;
                    }
                    lines_out.push(t.to_string());
                }
                let val = lines_out.join("\n");
                custom_raw.insert(field.key.trim().to_string(), val);
            }
        }
    }
    custom_raw.insert("ip".into(), ip.to_string());
    custom_raw.insert("cash_type".into(), cash_type.to_string());
    custom_raw.insert("ssh_password_used".into(), used_pw.to_string());

    let mut kassa_rows: Vec<UiRowDto> = Vec::new();
    let mut hw_rows: Vec<UiRowDto> = Vec::new();
    let mut other_rows: Vec<UiRowDto> = Vec::new();
    let mut problem_rows: Vec<UiRowDto> = Vec::new();
    let mut custom_section_rows: Vec<(i32, String, Vec<UiRowDto>)> = Vec::new();

    for (_fname, file) in &custom_files {
        if !file.collector.cash_types.is_empty()
            && !file
                .collector
                .cash_types
                .iter()
                .any(|t| t.trim() == cash_type)
        {
            continue;
        }
        let section = if file.collector.section.trim().is_empty() {
            "Прочее"
        } else {
            file.collector.section.trim()
        };
        let mut rows: Vec<UiRowDto> = Vec::new();
        for field in &file.fields {
                                    if field.hidden {
                continue;
            }
            if !field.cash_types.is_empty()
                && !field.cash_types.iter().any(|t| t.trim() == cash_type)
            {
                continue;
            }
            let raw = custom_raw
                .get(field.key.trim())
                .cloned()
                .unwrap_or_default();
            if field.hide_if_empty && raw.trim().is_empty() {
                continue;
            }
            let val = if raw.trim().is_empty() {
                field.fallback.clone()
            } else {
                raw.clone()
            };
            let mapped = field.map.get(&val).cloned().unwrap_or(val);
            rows.push(UiRowDto {
                k: if field.label.trim().is_empty() {
                    field.key.trim().to_string()
                } else {
                    field.label.trim().to_string()
                },
                v: mapped,
                cls: String::new(),
                fix: None,
                alias_key: None,
                fix_label: None,
                fix_confirm: None,
            });
        }
        if rows.is_empty() {
            continue;
        }
        match section {
            "Касса" => kassa_rows.append(&mut rows),
            "Оборудование" => hw_rows.append(&mut rows),
            "Проблемы" => problem_rows.append(&mut rows),
            "Прочее" | "" => other_rows.append(&mut rows),
            other => custom_section_rows.push((file.collector.order, other.to_string(), rows)),
        }
    }

    for (fname, file) in &custom_files {
        if !file.collector.cash_types.is_empty()
            && !file
                .collector
                .cash_types
                .iter()
                .any(|t| t.trim() == cash_type)
        {
            continue;
        }
        let all_rules: Vec<&CustomRuleDef> =
            file.rules.iter().chain(file.rule.iter()).collect();
        for (ridx, rule) in all_rules.into_iter().enumerate() {
            if rule.key.trim().is_empty() {
                continue;
            }
            if !rule.cash_types.is_empty()
                && !rule.cash_types.iter().any(|t| t.trim() == cash_type)
            {
                continue;
            }
            let actual = custom_raw
                .get(rule.key.trim())
                .map(String::as_str)
                .unwrap_or("");
            if custom_eval_rule_op(actual, &rule.op, &rule.value) {
                let msg = rule.message.replace("{value}", actual);
                let cls = if rule.severity == "error" {
                    "error"
                } else {
                    "warning"
                };
                let has_fix = !rule.fix_command.trim().is_empty();
                let row = UiRowDto {
                    k: if rule.label.trim().is_empty() {
                        rule.key.trim().to_string()
                    } else {
                        rule.label.trim().to_string()
                    },
                    v: msg,
                    cls: cls.to_string(),
                    fix: if has_fix {
                        Some(format!("toml:{fname}:{ridx}"))
                    } else {
                        None
                    },
                    alias_key: None,
                    fix_label: if has_fix && !rule.fix_label.trim().is_empty() {
                        Some(rule.fix_label.trim().to_string())
                    } else {
                        None
                    },
                    fix_confirm: if has_fix {
                        Some(rule.fix_confirm)
                    } else {
                        None
                    },
                };
                match rule.target_section.trim() {
                    "" | "Проблемы" => problem_rows.push(row),
                    "Касса" => kassa_rows.push(row),
                    "Оборудование" => hw_rows.push(row),
                    "Прочее" => other_rows.push(row),
                    other => {
                        if let Some(entry) = custom_section_rows.iter_mut().find(|(_, t, _)| t == other)
                        {
                            entry.2.push(row);
                        } else {
                            custom_section_rows
                                .push((file.collector.order, other.to_string(), vec![row]));
                        }
                    }
                }
            }
        }
    }

    let mut sections = vec![
        UiSectionDto { title: "Касса".into(), rows: kassa_rows },
        UiSectionDto { title: "Оборудование".into(), rows: hw_rows },
        UiSectionDto { title: "Прочее".into(), rows: other_rows },
    ];
    custom_section_rows.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    for (_, title, rows) in custom_section_rows {
        sections.push(UiSectionDto { title, rows });
    }
    if !problem_rows.is_empty() {
        sections.push(UiSectionDto { title: "Проблемы".into(), rows: problem_rows });
    }
    sections
}
pub async fn exec_cash_action(
    ip: &str,
    action: &str,
    data_dir: &Path,
    app_root: &Path,
) -> Result<String, String> {
    let session = connect_ssh(ip, data_dir).await?;
    if let Some(rest) = action.strip_prefix("toml:") {
        let parts: Vec<&str> = rest.splitn(2, ':').collect();
        if parts.len() == 2 {
            let fname = parts[0];
            let ridx: usize = parts[1].parse().unwrap_or(usize::MAX);
            let files = load_custom_collector_files(app_root);
            if let Some((_, file)) = files.into_iter().find(|(n, _)| n == fname) {
                let all_rules: Vec<CustomRuleDef> = file
                    .rules
                    .iter()
                    .cloned()
                    .chain(file.rule.iter().cloned())
                    .collect();
                if let Some(r) = all_rules.get(ridx) {
                    if !r.fix_command.trim().is_empty() {
                        let cmd = r.fix_command.replace("{ip}", ip);
                        append_app_log(
                            data_dir,
                            "audit",
                            "INFO",
                            &format!("{ip}: действие {action}"),
                        );
                        let res = session.exec(&cmd, Some(Duration::from_secs(30))).await;
                        session.disconnect().await;
                        return match res {
                            Ok(out) if out.exit_code == 0 => Ok(format!(
                                "{action}: выполнено ({})",
                                String::from_utf8_lossy(&out.stdout).trim()
                            )),
                            Ok(out) => Err(format!(
                                "{action}: код {} ({})",
                                out.exit_code,
                                String::from_utf8_lossy(&out.stderr).trim()
                            )),
                            Err(e) => Err(format!("{action}: ошибка {e}")),
                        };
                    }
                }
            }
        }
        session.disconnect().await;
        return Err(format!("Неизвестное toml-действие: {action}"));
    }
    let (cmd, timeout_secs, ignore_dc) = match action {
        "restart" => ("cash restart".to_string(), 60, false),
        "reboot" => ("cash reboot".to_string(), 10, true),
        other => {
            session.disconnect().await;
            return Err(format!("Неизвестное действие: {other}"));
        }
    };

    append_app_log(data_dir, "audit", "INFO", &format!("{ip}: действие {action}"));
    let res = session.exec(&cmd, Some(Duration::from_secs(timeout_secs))).await;
    session.disconnect().await;

    match res {
        Ok(out) if out.exit_code == 0 => Ok(format!("{action}: выполнено ({})", String::from_utf8_lossy(&out.stdout).trim())),
        Ok(out) => Err(format!("{action}: код {} ({})", out.exit_code, String::from_utf8_lossy(&out.stderr).trim())),
        Err(e) if ignore_dc => Ok(format!("{action}: команда отправлена ({e})")),
        Err(e) => Err(format!("{action}: ошибка {e}")),
    }
}

#[cfg_attr(feature = "public", allow(dead_code))]
fn human_size(bytes: u64) -> String {
    let units = ["Б", "КБ", "МБ", "ГБ", "ТБ"];
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1024.0 && u < units.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{bytes} {}", units[u])
    } else {
        format!("{v:.1} {}", units[u])
    }
}

#[derive(Clone, Serialize)]
pub struct LogsProgressPayload {
    pub ip: String,
    pub stage: String,
    pub percent: u8,
    pub active: bool,
}

#[cfg_attr(feature = "public", allow(dead_code))]
fn emit_logs_progress(app: &tauri::AppHandle, ip: &str, stage: impl Into<String>, percent: u8, active: bool) {
    use tauri::Emitter;
    let _ = app.emit(
        "logs-progress",
        LogsProgressPayload {
            ip: ip.to_string(),
            stage: stage.into(),
            percent,
            active,
        },
    );
}

#[cfg(not(feature = "public"))]
pub async fn collect_cash_logs(app: &tauri::AppHandle, ip: &str, data_dir: &Path) -> Result<String, String> {
    const MAX_BYTES: u64 = 512 * 1024 * 1024;
            #[cfg(not(feature = "public"))]
    const LOG_SOURCES: &[&str] = &[
        "/home/tc/storage/crystal-cash/logs",
        "/home/tc/storage/comproxy/logs",
        "/home/tc/storage/crystal-cash/modules/fiscalPrinter/templates",
        "/home/tc/storage/crystal-cash/config",
        "/home/tc/storage/status.txt",
    ];
    #[cfg(feature = "public")]
    const LOG_SOURCES: &[&str] = &["/var/log"];
    #[cfg(not(feature = "public"))]
    const REMOTE_ARCHIVE: &str = "/home/tc/storage/logs-cash.tar.gz";
    #[cfg(feature = "public")]
    const REMOTE_ARCHIVE: &str = "/var/tmp/logs-cash.tar.gz";

    emit_logs_progress(app, ip, format!("{ip}: подключение по SSH..."), 5, true);
    let session = match connect_ssh(ip, data_dir).await {
        Ok(s) => s,
        Err(e) => {
            emit_logs_progress(app, ip, "", 0, false);
            return Err(e);
        }
    };

    emit_logs_progress(app, ip, format!("{ip}: упаковка логов на кассе..."), 18, true);
    let joined = LOG_SOURCES
        .iter()
        .map(|s| format!("\"{s}\""))
        .collect::<Vec<_>>()
        .join(" ");
    let tar_cmd = format!(
        "rm -f '{REMOTE_ARCHIVE}'; tar -czf '{REMOTE_ARCHIVE}' {joined} 2>/dev/null || true"
    );
    if let Err(e) = session.exec(&tar_cmd, Some(Duration::from_secs(120))).await {
        session.disconnect().await;
        emit_logs_progress(app, ip, "", 0, false);
        return Err(format!("{ip}: упаковка логов — {e}"));
    }

    let bytes = match session
        .exec(&format!("wc -c < '{REMOTE_ARCHIVE}' 2>/dev/null || echo 0"), Some(Duration::from_secs(15)))
        .await
    {
        Ok(out) => String::from_utf8_lossy(&out.stdout)
            .trim()
            .parse::<u64>()
            .unwrap_or(0),
        Err(e) => {
            session.disconnect().await;
            emit_logs_progress(app, ip, "", 0, false);
            return Err(format!("{ip}: проверка размера логов — {e}"));
        }
    };

    if bytes == 0 {
        let _ = session.exec(&format!("rm -f '{REMOTE_ARCHIVE}'"), Some(Duration::from_secs(10))).await;
        session.disconnect().await;
        emit_logs_progress(app, ip, "", 0, false);
        return Err(format!("{ip}: архив логов пуст или не создан"));
    }

    if bytes > MAX_BYTES {
        let _ = session.exec(&format!("rm -f '{REMOTE_ARCHIVE}'"), Some(Duration::from_secs(10))).await;
        session.disconnect().await;
        emit_logs_progress(app, ip, "", 0, false);
        return Err(format!(
            "{ip}: архив {} больше лимита 512 МБ",
            human_size(bytes)
        ));
    }

    let dir = data_dir.join("collected");
    if let Err(e) = std::fs::create_dir_all(&dir) {
        session.disconnect().await;
        emit_logs_progress(app, ip, "", 0, false);
        return Err(format!("{ip}: создание папки логов — {e}"));
    }

    let final_name = format!("logs-cash_{ip}_{}.tar.gz", timestamp_label_utc());
    let target = dir.join(&final_name);
    let part = dir.join(format!("{final_name}.part"));

    let total_human = human_size(bytes);
    emit_logs_progress(app, ip, format!("{ip}: скачивание {total_human} (0%)..."), 25, true);

    let app_c = app.clone();
    let ip_c = ip.to_string();
    let part_c = part.clone();
    let total_h_c = total_human.clone();
    let poller = tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_millis(250));
        loop {
            tick.tick().await;
            let got = std::fs::metadata(&part_c).map(|m| m.len()).unwrap_or(0);
            if bytes > 0 {
                let dl_pct = ((got.saturating_mul(100)) / bytes).min(100) as u8;
                let bar_pct = 25 + ((dl_pct as u16 * 75) / 100) as u8;
                emit_logs_progress(
                    &app_c,
                    &ip_c,
                    format!("{ip_c}: скачивание {total_h_c} ({dl_pct}%)..."),
                    bar_pct,
                    true,
                );
            }
        }
    });

    let dl_res = session.scp_download(REMOTE_ARCHIVE, &part, false).await;
    poller.abort();

    if let Err(e) = dl_res {
        let _ = std::fs::remove_file(&part);
        let _ = session.exec(&format!("rm -f '{REMOTE_ARCHIVE}'"), Some(Duration::from_secs(10))).await;
        session.disconnect().await;
        emit_logs_progress(app, ip, "", 0, false);
        return Err(format!("{ip}: скачивание логов — {e}"));
    }

    let _ = session.exec(&format!("rm -f '{REMOTE_ARCHIVE}'"), Some(Duration::from_secs(10))).await;
    session.disconnect().await;

    if let Err(e) = std::fs::rename(&part, &target) {
        emit_logs_progress(app, ip, "", 0, false);
        return Err(format!("{ip}: сохранение архива — {e}"));
    }

    append_app_log(data_dir, "audit", "INFO", &format!("{ip}: собраны логи ({final_name}, {total_human})"));
    emit_logs_progress(app, ip, format!("{ip}: логи сохранены ({final_name}, {total_human})"), 100, false);
    super::launcher::open_folder_in_explorer(&dir);
    Ok(format!("{ip}: логи сохранены ({final_name}, {total_human})"))
}


