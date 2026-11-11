//! Батч HW-коллекторов: один shell-скрипт вместо серии exec.
//!
//! Кусок 6. keyboard/customer_display/barcode_scanner/scales повторяют
//! паттерн «cat XML + разбор», а scanner/scales ещё и листят
//! /sys/bus/usb/devices на каждое устройство. Скрипт отдаёт все файлы
//! между маркерами и USB-дерево одним блоком; разбор XML остаётся в
//! Python (ET/regex паритетен), меняется только источник текста.
//!
//! Формат секций — маркеры `===CC4HW:<key>===` / `===CC4HW:END===`:
//! содержимое XML многострочное, KEY=VALUE из probe не подходит.
//! Отказ cat гасится `2>/dev/null` и пустой секцией, финальный
//! `exit 0` гарантирует успех execute.

use std::collections::HashMap;

/// Маркер начала секции (ключ подставляется скриптом).
pub const SECTION_PREFIX: &str = "===CC4HW:";
/// Маркер конца секции.
pub const SECTION_END: &str = "===CC4HW:END===";

const BASE: &str = "/home/tc/storage/crystal-cash/config";

/// Скрипт-батч: все HW-файлы и USB-дерево одним exec.
pub fn hw_script() -> String {
    let mut s = String::new();
    let mut section = |key: &str, cmd: &str| {
        // echo "" перед маркером: файл без завершающего перевода
        // строки склеил бы маркер с последней строкой содержимого.
        s.push_str(&format!("echo \"\"\necho {SECTION_PREFIX}{key}===\n{cmd}\n"));
    };
    section(
        "keyboard",
        &format!("cat {BASE}/modules/keyboard-config.xml 2>/dev/null"),
    );
    section(
        "display",
        &format!("cat {BASE}/plugins/customerDisplay-firich-config.xml 2>/dev/null"),
    );
    section(
        "scanner",
        &format!("cat {BASE}/plugins/barcodeScanner-serial-config.xml 2>/dev/null"),
    );
    // Порядок scales-вариантов паритетен scales._XML_PATHS: первый
    // файл с портами выигрывает.
    section(
        "scales_shtrih",
        &format!("cat {BASE}/plugins/scales-shtrih-config.xml 2>/dev/null"),
    );
    section(
        "scales_massa",
        &format!("cat {BASE}/plugins/scales-massa-config.xml 2>/dev/null"),
    );
    section(
        "scales",
        &format!("cat {BASE}/plugins/scales-config.xml 2>/dev/null"),
    );
    section(
        "usb",
        // Тот же цикл, что в _usb_mapper.check_usb_connected: пары
        // vendor:product из /sys/bus/usb/devices.
        "for dev in /sys/bus/usb/devices/*; do \\\n  \
         [ -f \"$dev/idVendor\" -a -f \"$dev/idProduct\" ] && \\\n  \
         echo \"$(cat $dev/idVendor):$(cat $dev/idProduct)\"; \\\ndone 2>/dev/null",
    );
    s.push_str(&format!("echo {SECTION_END}\nexit 0\n"));
    s
}

/// Разрез вывода батча по маркерам. Секция без контента (файл не
/// найден) — пустая строка; секции, которых нет в выводе, в карте
/// отсутствуют; неизвестные маркеры пропускаются.
pub fn parse_sections(stdout: &str) -> HashMap<&'static str, String> {
    const KNOWN: [&str; 7] = [
        "keyboard",
        "display",
        "scanner",
        "scales_shtrih",
        "scales_massa",
        "scales",
        "usb",
    ];
    let mut sections: HashMap<&'static str, String> = HashMap::new();
    let mut current: Option<&'static str> = None;
    let mut close = |sections: &mut HashMap<&'static str, String>,
                     current: &Option<&'static str>| {
        // Пустая строка-разделитель скрипта осела в секции хвостовым
        // '\n' — срезаем (сам файл хвостового '\n' в cat-выводе не
        // даёт: lines() его не порождает).
        if let Some(k) = current {
            if let Some(e) = sections.get_mut(k) {
                while e.ends_with('\n') {
                    e.pop();
                }
            }
        }
    };
    for line in stdout.lines() {
        let line = line.trim_end_matches('\r');
        if line == SECTION_END {
            close(&mut sections, &current);
            current = None;
            continue;
        }
        if let Some(rest) = line.strip_prefix(SECTION_PREFIX) {
            if let Some(key) = rest.strip_suffix("===") {
                close(&mut sections, &current);
                current = KNOWN.iter().copied().find(|k| *k == key);
                if let Some(key) = current {
                    sections.entry(key).or_default();
                }
                continue;
            }
        }
        if let Some(key) = current {
            let entry = sections.entry(key).or_default();
            if !entry.is_empty() {
                entry.push('\n');
            }
            entry.push_str(line);
        }
    }
    close(&mut sections, &current);
    sections
}
