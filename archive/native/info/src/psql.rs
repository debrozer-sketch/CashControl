
pub const PSQL_NOT_FOUND_MARKER: &str = "CASHCONTROL_PSQL_NOT_FOUND";
pub const PSQL_SOCKET_MISS_MARKER: &str = "CASHCONTROL_PSQL_SOCKET_MISS";

pub const TCP_HOST: &str = "127.0.0.1";

pub const PSQL_NOT_FOUND_ERROR: &str = "psql не найден на кассе: нет в PATH и в /usr/local/bin, /usr/bin, /usr/local/pgsql/bin, /opt/postgresql/*/bin. Проверка не выполнялась";

pub const BOTH_TRANSPORTS_NOTE: &str = "проверены оба подключения: unix-сокет и 127.0.0.1";

const ERROR_MAX_LEN: usize = 200;

const READ_ONLY_BAN: &str = "команда проверки обязана остаться чтением, найдено {found}. Файлы с кассы вроде /home/tc/storage/drawer.sql — это процедура исправления (внутри UPDATE), их выполнение писало бы в базу боевой кассы при каждом обновлении панели. Смотри докстринг _psql.py";

fn key_valid(key: &str) -> bool {
    !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

const PSQL_SEARCH: &str = "PSQL=$(command -v psql 2>/dev/null || ls /usr/local/bin/psql /usr/bin/psql /usr/local/pgsql/bin/psql /opt/postgresql/*/bin/psql 2>/dev/null | head -1); [ -z \"$PSQL\" ] && { echo \"CASHCONTROL_PSQL_NOT_FOUND\" >&2; exit 127; }; ";

fn is_word_char(c: char) -> bool {
        c.is_alphanumeric() || c == '_'
}

fn has_file_flag(command: &str) -> bool {
    let chars: Vec<char> = command.chars().collect();
    for i in 0..chars.len() {
        if chars[i] != '-' {
            continue;
        }
                if i > 0 && (chars[i - 1] == '-' || is_word_char(chars[i - 1])) {
            continue;
        }
        let after_dashes = if chars.get(i + 1) == Some(&'-') { 2 } else { 1 };
        let rest: String = chars[i + after_dashes..].iter().collect();
                for candidate in ["f", "file"] {
            if let Some(tail) = rest.strip_prefix(candidate) {
                                if tail
                    .chars()
                    .next()
                    .is_none_or(|c| !(is_word_char(c) || c == '-'))
                {
                    return true;
                }
            }
        }
    }
    false
}

fn has_file_meta(command: &str) -> bool {
    let chars: Vec<char> = command.chars().collect();
    for i in 0..chars.len() {
        if chars[i] != '\\' {
            continue;
        }
        let Some(&c) = chars.get(i + 1) else {
            continue;
        };
        if !c.eq_ignore_ascii_case(&'i') {
            continue;
        }
        let rest: String = chars[i + 2..].iter().collect();
        let rest_lower = rest.to_lowercase();
        for suffix in ["r", "nclude", ""] {
            let Some(tail) = rest_lower.strip_prefix(suffix) else {
                continue;
            };
                                    let matched = rest.len() - tail.len();
            if rest
                .chars()
                .nth(matched)
                .is_none_or(|c| !c.is_ascii_alphabetic())
            {
                return true;
            }
        }
    }
    false
}

const WRITE_VERBS: [&str; 8] = [
    "update", "insert", "delete", "drop", "alter", "truncate", "create", "grant",
];

fn write_verb_in(command: &str) -> bool {
    let mut token = String::new();
    for c in command.chars().chain(std::iter::once(' ')) {
        if is_word_char(c) {
            token.push(c);
        } else {
            if WRITE_VERBS.contains(&token.to_lowercase().as_str()) {
                return true;
            }
            token.clear();
        }
    }
    false
}

pub fn read_only_violation(command: &str) -> Option<String> {
    let mut found: Vec<&str> = Vec::new();
    if has_file_flag(command) {
        found.push("флаг -f/--file (выполнение файла)");
    }
    if has_file_meta(command) {
        found.push("мета-команда \\i (выполнение файла)");
    }
    if write_verb_in(command) {
        found.push("операция записи в БД");
    }
    (!found.is_empty()).then(|| READ_ONLY_BAN.replace("{found}", &found.join(", ")))
}

fn query(key: &str) -> String {
    format!("SELECT property_value FROM sales_management_properties WHERE property_key = '{key}';")
}

fn invoke(sql: &str, host: Option<&str>) -> String {
    let host_arg = host.map(|h| format!("-h {h} ")).unwrap_or_default();
    format!("\"$PSQL\" -U postgres {host_arg}-d catalog -t -A -c \"{sql}\"")
}

pub const KEY_INVALID_ERROR: &str =
    "ключ свойства недопустим: ожидаются буквы, цифры и подчёркивание";

pub fn build_read_command(key: &str) -> Result<String, &'static str> {
    if !key_valid(key) {
        return Err(KEY_INVALID_ERROR);
    }
    let sql = query(key);
    let socket_run = invoke(&sql, None);
    let tcp_run = invoke(&sql, Some(TCP_HOST));
    let command = format!(
        "{PSQL_SEARCH}OUT=$({socket_run} 2>/dev/null); RC=$?; \
         if [ \"$RC\" -ne 0 ]; then \
         echo \"{PSQL_SOCKET_MISS_MARKER}\" >&2; \
         OUT=$({tcp_run} 2>/dev/null); RC=$?; \
         if [ \"$RC\" -ne 0 ]; then \
         {tcp_run} 1>/dev/null; exit $?; \
         fi; fi; \
         printf '%s\\n' \"$OUT\""
    );
    match read_only_violation(&command) {
        Some(_) => Err(KEY_INVALID_ERROR),
        None => Ok(command),
    }
}

pub fn clean_error(stderr: &str, exit_code: i64) -> String {
    let text = stderr
        .replace(PSQL_NOT_FOUND_MARKER, " ")
        .replace(PSQL_SOCKET_MISS_MARKER, " ");
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        return format!("psql завершился с кодом {exit_code}");
    }
    let mut truncated: String = text.chars().take(ERROR_MAX_LEN).collect();
    if text.chars().count() > ERROR_MAX_LEN {
        truncated.push('…');
    }
    truncated
}

pub fn interpret(
    exit_code: i64,
    stdout: &str,
    stderr: &str,
    key: &str,
) -> (Option<String>, Option<String>) {
    let stderr = stderr.trim();
    let stdout = stdout.trim();

            if stderr.contains(PSQL_NOT_FOUND_MARKER) {
        return (None, Some(PSQL_NOT_FOUND_ERROR.to_string()));
    }

    if exit_code != 0 {
        let mut text = clean_error(stderr, exit_code);
        if stderr.contains(PSQL_SOCKET_MISS_MARKER) {
            text = format!("{text} ({BOTH_TRANSPORTS_NOTE})");
        }
        return (None, Some(text));
    }

    if !stdout.is_empty() && !stdout.to_lowercase().contains("row") {
        return (Some(stdout.to_string()), None);
    }

    (None, Some(format!("{key} не найдена")))
}
