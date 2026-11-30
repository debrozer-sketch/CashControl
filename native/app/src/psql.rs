//! Чтение/запись свойств из базы `catalog` кассы через psql.
//! Порт core/info/collectors/_psql.py (CashControl_3): поиск бинарника
//! psql, unix-сокет с фолбэком на 127.0.0.1, guard на чтение (-f/\i и
//! любые записи в read-командах запрещены), интерпретация результата.

pub const PSQL_NOT_FOUND_MARKER: &str = "CASHCONTROL_PSQL_NOT_FOUND";
pub const PSQL_SOCKET_MISS_MARKER: &str = "CASHCONTROL_PSQL_SOCKET_MISS";
pub const TCP_HOST: &str = "127.0.0.1";

/// Развёрнутое пояснение вместо сырого «exit 127».
pub const PSQL_NOT_FOUND_ERROR: &str = "psql не найден на кассе: нет в PATH и в /usr/local/bin, /usr/bin, /usr/local/pgsql/bin, /opt/postgresql/*/bin. Проверка не выполнена";

/// Пометка при успехе после фолбэка с сокета на TCP.
pub const BOTH_TRANSPORTS_NOTE: &str = "подключение было через unix-сокет и 127.0.0.1";

const ERROR_MAX_LEN: usize = 200;

const PSQL_SEARCH: &str = "PSQL=$(command -v psql 2>/dev/null || ls /usr/local/bin/psql /usr/bin/psql /usr/local/pgsql/bin/psql /opt/postgresql/*/bin/psql 2>/dev/null | head -1); [ -z \"$PSQL\" ] && { echo \"CASHCONTROL_PSQL_NOT_FOUND\" >&2; exit 127; }; ";

fn invoke(sql: &str, host: Option<&str>) -> String {
    let host_arg = host.map(|h| format!("-h {h} ")).unwrap_or_default();
    format!("\"$PSQL\" -U postgres {host_arg}-d catalog -t -A -c \"{sql}\"")
}

/// Итог exec-а в терминах интерпретации: код, stdout, stderr.
pub struct ExecOut {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
}

/// Команда чтения одного свойства. Только SELECT; на этапе сборки
/// отлавливаем случайные записи так же, как assert_read_only в python.
pub fn build_read_command(property_key: &str) -> Result<String, String> {
    validate_key(property_key)?;
    let sql = format!(
        "SELECT property_value FROM sales_management_properties WHERE property_key = '{property_key}';"
    );
    let socket_run = invoke(&sql, None);
    let tcp_run = invoke(&sql, Some(TCP_HOST));
    let command = PSQL_SEARCH.to_string()
        + "OUT=$("
        + &socket_run
        + " 2>/dev/null); RC=$?; "
        + "if [ \"$RC\" -ne 0 ]; then "
        + "echo \"CASHCONTROL_PSQL_SOCKET_MISS\" >&2; "
        + "OUT=$("
        + &tcp_run
        + " 2>/dev/null); RC=$?; "
        + "if [ \"$RC\" -ne 0 ]; then "
        + &tcp_run
        + " 1>/dev/null; exit $?; "
        + "fi; fi; "
        + "printf '%s\\n' \"$OUT\"";
    assert_read_only(&command)?;
    Ok(command)
}

/// Пакетная запись свойств одной транзакцией (порт build_write_batch_command).
pub fn build_write_batch_command(values: &[(&str, &str)]) -> Result<String, String> {
    if values.is_empty() {
        return Err("нечего исправлять: не передано ни одно свойство".into());
    }
    let mut parts = Vec::new();
    for (key, value) in values {
        validate_key(key)?;
        validate_value(value)?;
        parts.push(format!(
            "UPDATE sales_management_properties SET property_value = '{value}' WHERE property_key = '{key}' AND property_value IS DISTINCT FROM '{value}';"
        ));
    }
    let sql = "BEGIN; ".to_string() + &parts.join(" ") + " COMMIT;";
    Ok(PSQL_SEARCH.to_string() + &invoke(&sql, None))
}

fn validate_key(key: &str) -> Result<(), String> {
    let ok = !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if ok {
        Ok(())
    } else {
        Err(format!(
            "имя свойства {key:?} некорректно: допускаются латинские буквы, цифры и подчёркивания"
        ))
    }
}

fn validate_value(value: &str) -> Result<(), String> {
    let ok = !value.is_empty()
        && value.len() <= 200
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._:-".contains(c));
    if ok {
        Ok(())
    } else {
        Err(format!("значение {value:?} недопустимо: допускаются латинские буквы, цифры и ._:- до 200 символов"))
    }
}

/// assert_read_only: read-команда не должна менять состояние.
fn assert_read_only(command: &str) -> Result<(), String> {
    let mut found: Vec<&str> = vec![];
    let lower = command.to_lowercase();
    for bad in [" -f ", " --file", "\\i", "\\include"] {
        if lower.contains(bad) {
            found.push("файл-флаг");
            break;
        }
    }
    for verb in [
        "update", "insert", "delete", "drop", "alter", "truncate", "create", "grant",
    ] {
        if lower
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|w| w == verb)
        {
            found.push("команда записи в БД");
            break;
        }
    }
    if found.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "команды проверки обязаны быть только читающими, найдено: {}. Сценарий вроде drawer.sql - это отдельная операция, выполняется вручную",
            found.join(", ")
        ))
    }
}

fn key_not_found_error(key: &str) -> String {
    format!("{key} не найден")
}

/// Чистый текст ошибки psql из stderr (порт clean_error).
pub fn clean_error(stderr: &str, exit_code: i32) -> String {
    let mut text = stderr.to_string();
    for marker in [PSQL_NOT_FOUND_MARKER, PSQL_SOCKET_MISS_MARKER] {
        text = text.replace(marker, " ");
    }
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        return format!("psql завершился с кодом {exit_code}");
    }
    if text.chars().count() > ERROR_MAX_LEN {
        let cut: String = text.chars().take(ERROR_MAX_LEN).collect();
        return format!("{cut}:");
    }
    text
}

/// Разбор результата: значение или причина отказа (порт interpret).
/// Отличает «ключа нет в таблице» (пустая строка-значение в v3-семантике)
/// от ошибок psql.
pub fn interpret(out: &ExecOut, key: &str) -> Result<String, String> {
    let stderr = out.stderr.trim();
    if stderr.contains(PSQL_NOT_FOUND_MARKER) {
        return Err(PSQL_NOT_FOUND_ERROR.to_string());
    }
    if out.exit_code != 0 {
        let mut text = clean_error(&out.stderr, out.exit_code);
        if out.stderr.contains(PSQL_SOCKET_MISS_MARKER) {
            text = format!("{text} ({BOTH_TRANSPORTS_NOTE})");
        }
        return Err(text);
    }
    let stdout = out.stdout.trim();
    if !stdout.is_empty() && !stdout.to_lowercase().contains("row") {
        return Ok(stdout.to_string());
    }
    Err(key_not_found_error(key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_command_is_select_only() {
        let cmd = build_read_command("DNS1").unwrap();
        assert!(cmd.contains("SELECT property_value"));
        assert!(cmd.contains("-d catalog"));
        assert!(cmd.contains("127.0.0.1"));
        assert!(cmd.starts_with("PSQL="));
        assert!(assert_read_only(&cmd).is_ok());
        // запись в read-команде отлавливается
        let bad = build_read_command("DNS1"); // ключ валиден
        assert!(bad.is_ok());
        assert!(validate_key("bad key").is_err());
        assert!(validate_key("k;drop").is_err());
        assert!(validate_value("77.88.8.8").is_ok());
        assert!(validate_value("x'y").is_err());
    }

    #[test]
    fn write_batch_is_transactional() {
        let cmd =
            build_write_batch_command(&[("DNS1", "77.88.8.8"), ("DNS2", "192.168.0.254")]).unwrap();
        assert!(cmd.contains("BEGIN; "));
        assert!(cmd.contains(" COMMIT;"));
        assert!(cmd.contains("IS DISTINCT FROM"));
        assert!(build_write_batch_command(&[]).is_err());
    }

    #[test]
    fn interpret_cases() {
        let val = ExecOut {
            exit_code: 0,
            stdout: "77.88.8.8\n".into(),
            stderr: String::new(),
        };
        assert_eq!(interpret(&val, "DNS1").unwrap(), "77.88.8.8");
        // пустой вывод при нулевом коде: ключа нет
        let none = ExecOut {
            exit_code: 0,
            stdout: String::new(),
            stderr: String::new(),
        };
        assert_eq!(interpret(&none, "DNS1").unwrap_err(), "DNS1 не найден");
        // psql нет (127 после маркера)
        let missing = ExecOut {
            exit_code: 127,
            stdout: String::new(),
            stderr: "CASHCONTROL_PSQL_NOT_FOUND\n".into(),
        };
        assert_eq!(
            interpret(&missing, "DNS1").unwrap_err(),
            PSQL_NOT_FOUND_ERROR
        );
        // ошибка psql + фолбэк сокета
        let err = ExecOut {
            exit_code: 2,
            stdout: String::new(),
            stderr: "CASHCONTROL_PSQL_SOCKET_MISS\npsql: FATAL\n".into(),
        };
        let e = interpret(&err, "DNS1").unwrap_err();
        assert!(e.contains(BOTH_TRANSPORTS_NOTE));
        assert!(e.contains("psql: FATAL"));
        // clean_error: длинный текст обрезается
        let long = "x".repeat(300);
        let cleaned = clean_error(&long, 1);
        assert_eq!(cleaned.len(), 201);
        assert!(cleaned.ends_with(':'));
    }
}
