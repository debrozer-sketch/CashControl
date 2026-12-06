
use std::collections::HashMap;

pub const SECTION_PREFIX: &str = "===CC4HW:";
pub const SECTION_END: &str = "===CC4HW:END===";

const BASE: &str = "/home/tc/storage/crystal-cash/config";

pub fn hw_script() -> String {
    let mut s = String::new();
    let mut section = |key: &str, cmd: &str| {
                        s.push_str(&format!(
            "echo \"\"\necho {SECTION_PREFIX}{key}===\n{cmd}\n"
        ));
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
                        "for dev in /sys/bus/usb/devices/*; do \\\n  \
         [ -f \"$dev/idVendor\" -a -f \"$dev/idProduct\" ] && \\\n  \
         echo \"$(cat $dev/idVendor):$(cat $dev/idProduct)\"; \\\ndone 2>/dev/null",
    );
    s.push_str(&format!("echo {SECTION_END}\nexit 0\n"));
    s
}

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
    let close = |sections: &mut HashMap<&'static str, String>, current: &Option<&'static str>| {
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
