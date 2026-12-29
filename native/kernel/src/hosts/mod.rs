//! Чистая логика формата OpenSSH `known_hosts` без файлового IO.
//!
//! Разбор, проверка доверия, слияние записей, удаление и сериализация
//! выполняются над строками и срезами. Чтение и запись файла, блокировка и
//! атомарная замена остаются обязанностью адаптера `cc-ssh`.

/// Решение о доверии ключу хоста по записям `known_hosts`.
///
/// # Contracts
/// - Requires: формируется [`decide`].
/// - Ensures: `Trusted` означает совпадение ключа для хоста, `FirstUse` —
///   записей для хоста нет, `Mismatch` — запись есть, но ключ другой.
/// - Errors: не применимо (это тип).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostKeyDecision {
    Trusted,
    FirstUse,
    Mismatch,
}

/// Запись `known_hosts`: выражение хоста и ключ OpenSSH.
///
/// # Contracts
/// - Requires: создаётся [`parse_entries`] или вызывающим кодом.
/// - Ensures: `host` — выражение хоста, `key` — строка ключа OpenSSH
///   (`algo base64...`).
/// - Errors: не применимо.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostKeyEntry {
    pub host: String,
    pub key: String,
}

/// Строит выражение хоста для `known_hosts`.
///
/// Порт 22 печатается без скобок, нестандартный порт — как `[host]:port`.
///
/// # Contracts
/// - Requires: произвольная строка `host`.
/// - Ensures: результат непуст; при `port != 22` имеет вид `[{host}]:{port}`.
/// - Errors: не возвращает ошибок.
pub fn host_expr(host: &str, port: u16) -> String {
    if port == 22 {
        host.to_string()
    } else {
        format!("[{host}]:{port}")
    }
}

/// Разбирает непустые незакомментированные записи `known_hosts`.
///
/// Пустые строки, комментарии (`#`), хешированные строки (`|...`) и строки
/// без пробела-разделителя игнорируются. Строка обрезается по краям,
/// разделитель — первый пробел.
///
/// # Contracts
/// - Requires: произвольный текст `text`.
/// - Ensures: возвращены записи в исходном порядке; для каждой записи
///   `host` непуст, а `key` содержит остаток строки после первого пробела.
/// - Errors: не возвращает ошибок.
pub fn parse_entries(text: &str) -> Vec<HostKeyEntry> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('|') || line.starts_with('#') {
            continue;
        }
        if let Some((host, key)) = line.split_once(' ') {
            out.push(HostKeyEntry {
                host: host.to_string(),
                key: key.to_string(),
            });
        }
    }
    out
}

/// Извлекает строки, которые адаптер должен сохранить без изменений:
/// комментарии и хешированные записи.
///
/// # Contracts
/// - Requires: произвольный текст `text`.
/// - Ensures: возвращены обрезанные непустые строки, начинающиеся с `|` или
///   `#`, в исходном порядке.
/// - Errors: не возвращает ошибок.
pub fn foreign_lines(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if !line.is_empty() && (line.starts_with('|') || line.starts_with('#')) {
            out.push(line.to_string());
        }
    }
    out
}

/// Проверяет наличие хотя бы одной записи для хоста и порта.
///
/// # Contracts
/// - Requires: произвольные `entries`, `host` и `port`.
/// - Ensures: `true`, если есть запись с выражением [`host_expr`].
/// - Errors: не возвращает ошибок.
pub fn has_entry(entries: &[HostKeyEntry], host: &str, port: u16) -> bool {
    let expr = host_expr(host, port);
    entries.iter().any(|entry| entry.host == expr)
}

/// Проверяет ключ хоста по записям `known_hosts`.
///
/// # Contracts
/// - Requires: произвольные `entries`, `host`, `port`, `key_openssh`.
/// - Ensures: `Trusted` при совпадении ключа для выражения хоста,
///   `Mismatch` при наличии других ключей для этого хоста, иначе `FirstUse`.
/// - Errors: не возвращает ошибок.
pub fn decide(
    entries: &[HostKeyEntry],
    host: &str,
    port: u16,
    key_openssh: &str,
) -> HostKeyDecision {
    let expr = host_expr(host, port);
    let mut has_record = false;
    for entry in entries {
        if entry.host == expr {
            has_record = true;
            if entry.key == key_openssh {
                return HostKeyDecision::Trusted;
            }
        }
    }
    if has_record {
        HostKeyDecision::Mismatch
    } else {
        HostKeyDecision::FirstUse
    }
}

/// Добавляет или заменяет запись для хоста.
///
/// Если для хоста уже есть запись с тем же ключом, возвращается `None`:
/// адаптеру не нужно переписывать файл (это сохраняет исходный порядок и
/// возможные дубликаты). Иначе возвращается новый список: первая запись
/// хоста заменяется новым ключом, остальные записи этого хоста удаляются,
/// порядок прочих хостов сохраняется, при отсутствии хоста запись
/// добавляется в конец.
///
/// # Contracts
/// - Requires: произвольные `entries`, `host`, `port`, `key_openssh`.
/// - Ensures: `None` только при наличии точной записи для хоста; `Some`
///   содержит не более одной записи для этого хоста с ключом `key_openssh`.
/// - Errors: не возвращает ошибок.
pub fn merge_record(
    entries: &[HostKeyEntry],
    host: &str,
    port: u16,
    key_openssh: &str,
) -> Option<Vec<HostKeyEntry>> {
    let expr = host_expr(host, port);
    let mut records = Vec::with_capacity(entries.len().saturating_add(1));
    let mut replaced = false;
    for entry in entries {
        if entry.host == expr {
            if entry.key == key_openssh {
                return None;
            }
            if !replaced {
                records.push(HostKeyEntry {
                    host: expr.clone(),
                    key: key_openssh.to_string(),
                });
                replaced = true;
            }
            continue;
        }
        records.push(entry.clone());
    }
    if !replaced {
        records.push(HostKeyEntry {
            host: expr,
            key: key_openssh.to_string(),
        });
    }
    Some(records)
}

/// Удаляет все записи для хоста.
///
/// # Contracts
/// - Requires: произвольные `entries`, `host`, `port`.
/// - Ensures: возвращены записи без выражения хоста в исходном порядке и
///   количество удалённых записей.
/// - Errors: не возвращает ошибок.
pub fn forget_entries(
    entries: &[HostKeyEntry],
    host: &str,
    port: u16,
) -> (Vec<HostKeyEntry>, usize) {
    let expr = host_expr(host, port);
    let mut kept = Vec::with_capacity(entries.len());
    let mut removed = 0usize;
    for entry in entries {
        if entry.host == expr {
            removed = removed.saturating_add(1);
        } else {
            kept.push(entry.clone());
        }
    }
    (kept, removed)
}

/// Сериализует записи и посторонние строки в текст `known_hosts`.
///
/// Сначала печатаются записи `host key`, затем посторонние строки; каждая
/// строка завершается `\n`.
///
/// # Contracts
/// - Requires: произвольные `records` и `foreign`.
/// - Ensures: результат состоит из строк `host key` для каждой записи и
///   переданных посторонних строк; пустой вход даёт пустую строку.
/// - Errors: не возвращает ошибок.
pub fn render_file(records: &[HostKeyEntry], foreign: &[String]) -> String {
    let mut out = String::new();
    for entry in records {
        out.push_str(&entry.host);
        out.push(' ');
        out.push_str(&entry.key);
        out.push('\n');
    }
    for line in foreign {
        out.push_str(line);
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod hosts_props;
