// Проверка разбора collectors/*.toml движком: tomlcheck <путь к toml>...
use cashcontrol_tauri_lib as _;

fn main() {
    for path in std::env::args().skip(1) {
        match std::fs::read_to_string(&path) {
            Ok(raw) => match toml::from_str::<cashcontrol_tauri_lib::cash_ops::CustomCollectorFileDebug>(&raw) {
                Ok(f) => println!(
                    "{path}: OK id={} section={} fields={} rules={}",
                    f.collector.id,
                    f.collector.section,
                    f.fields.len(),
                    f.rules.len() + f.rule.len()
                ),
                Err(e) => println!("{path}: PARSE ERROR: {e}"),
            },
            Err(e) => println!("{path}: READ ERROR: {e}"),
        }
    }
}
