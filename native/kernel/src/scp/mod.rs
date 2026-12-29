/// Разобранный заголовок SCP-протокола вида `C<mode> <size> <name>`.
///
/// # Contracts
/// - Requires: создаётся через [`ScpHeader::parse`].
/// - Ensures: `mode` в `1..=0o7777`, `size` — неотрицательное `u64`, `name`
///   прошло проверку `valid_name` (непустое, без traversal и управляющих
///   символов, кавычек протокола).
/// - Errors: не применимо.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScpHeader {
    pub mode: u32,
    pub size: u64,
    pub name: String,
}

/// Ошибка разбора SCP-заголовка или построения SCP-команды.
///
/// # Contracts
/// - Requires: нет, формируется валидаторами модуля.
/// - Ensures: вариант кодирует конкретное нарушение (пустое имя, traversal,
///   недопустимый символ, режим, размер, NUL, перевод строки, заголовок).
/// - Errors: не применимо (это тип ошибки).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScpError {
    EmptyName,
    Traversal,
    IllegalChar(char),
    BadMode,
    BadSize,
    Nul,
    Newline,
    InvalidHeader,
}

impl std::fmt::Display for ScpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ScpError::EmptyName => write!(f, "пустое имя файла"),
            ScpError::Traversal => write!(f, "недопустимое имя (traversal)"),
            ScpError::IllegalChar(c) => write!(f, "недопустимый символ: {c:?}"),
            ScpError::BadMode => write!(f, "некорректный режим"),
            ScpError::BadSize => write!(f, "некорректный размер"),
            ScpError::Nul => write!(f, "NUL-байт запрещён"),
            ScpError::Newline => write!(f, "перевод строки запрещён"),
            ScpError::InvalidHeader => write!(f, "некорректный SCP-заголовок"),
        }
    }
}

impl std::error::Error for ScpError {}

fn valid_name(name: &str) -> Result<(), ScpError> {
    if name.is_empty() {
        return Err(ScpError::EmptyName);
    }
    if name == "." || name == ".." || name.contains('/') || name.contains('\\') {
        return Err(ScpError::Traversal);
    }
    for c in name.chars() {
        if c == '\0' {
            return Err(ScpError::Nul);
        }
        if c == '\n' || c == '\r' {
            return Err(ScpError::Newline);
        }
        if c.is_control() {
            return Err(ScpError::IllegalChar(c));
        }
    }
    Ok(())
}

fn is_safe_shell_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(b, b'_' | b'@' | b'%' | b'+' | b'=' | b':' | b',' | b'.' | b'/' | b'-')
}

pub(super) trait StrSink {
    fn push_str(&mut self, s: &str);
}

impl StrSink for String {
    fn push_str(&mut self, s: &str) {
        String::push_str(self, s);
    }
}

pub(super) trait ByteSink {
    fn push_byte(&mut self, b: u8);
}

impl ByteSink for String {
    fn push_byte(&mut self, b: u8) {
        self.push(b as char);
    }
}

impl ScpHeader {
    /// Разбирает строку заголовка SCP `C<mode> <size> <name>`.
    ///
    /// Правила: NUL/CR/LF запрещены во всей строке; префикс `C`; поля
    /// разделяются ровно одним пробелом (`splitn(3, ' ')`, имя может содержать
    /// пробелы). `mode` — непустая восьмеричная строка (ведущие нули
    /// допустимы), значение `1..=0o7777`. `size` — непустая десятичная
    /// строка, помещающаяся в `u64`. `name` — непустое, не `.` и не `..`,
    /// без `/` и `\`, без NUL/CR/LF и любых управляющих символов; печатные
    /// не-ASCII (например кириллица) допустимы.
    ///
    /// # Contracts
    /// - Requires: произвольная строка `line`.
    /// - Ensures: при `Ok` возвращён `ScpHeader` с проверенными полями;
    ///   `put_command` для этих полей воспроизводит канонический заголовок.
    /// - Errors: `Nul`/`Newline` при NUL/CR/LF; `InvalidHeader` при отсутствии
    ///   префикса `C` или нехватке полей; `BadMode` при невосьмеричном,
    ///   нулевом или превышающем `0o7777` режиме; `BadSize` при нечисловом
    ///   или переполняющем `u64` размере; `EmptyName`/`Traversal`/`Nul`/
    ///   `Newline`/`IllegalChar` из проверки имени.
    pub fn parse(line: &str) -> Result<ScpHeader, ScpError> {
        if line.contains('\0') {
            return Err(ScpError::Nul);
        }
        if line.contains('\n') || line.contains('\r') {
            return Err(ScpError::Newline);
        }
        let rest = line.strip_prefix('C').ok_or(ScpError::InvalidHeader)?;
        let mut parts = rest.splitn(3, ' ');
        let mode_s = parts.next().ok_or(ScpError::InvalidHeader)?;
        let size_s = parts.next().ok_or(ScpError::InvalidHeader)?;
        let name = parts.next().ok_or(ScpError::InvalidHeader)?.to_string();
        if mode_s.is_empty() || !mode_s.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
            return Err(ScpError::BadMode);
        }
        let mode = u32::from_str_radix(mode_s, 8).map_err(|_| ScpError::BadMode)?;
        if mode == 0 || mode > 0o7777 {
            return Err(ScpError::BadMode);
        }
        if size_s.is_empty() || !size_s.bytes().all(|b| b.is_ascii_digit()) {
            return Err(ScpError::BadSize);
        }
        let size = size_s.parse::<u64>().map_err(|_| ScpError::BadSize)?;
        valid_name(&name)?;
        Ok(ScpHeader { mode, size, name })
    }
}

/// Построитель безопасных SCP-команд и wire-строк.
///
/// # Contracts
/// - Requires: нет, тип нулевого размера.
/// - Ensures: все команды экранируют путь и нейтрализуют ведущий дефис.
/// - Errors: методы возвращают [`ScpError`] на управляющих символах или
///   недопустимых именах.
pub struct ScpWire;

impl ScpWire {
    /// Экранирует путь для удалённой shell-команды.
    ///
    /// Управляющие символы (`c.is_control()`), включая NUL/CR/LF, отклоняются.
    /// Пустая строка даёт `''`. Безопасный алфавит
    /// `[A-Za-z0-9_@%+=:,./-]` возвращается как есть; иначе путь
    /// заключается в одинарные кавычки с экранированием `'` как `'\''`.
    /// Печатные не-ASCII символы допустимы и попадают в кавычки.
    ///
    /// # Contracts
    /// - Requires: произвольная строка `path`.
    /// - Ensures: при `Ok` результат непуст, не содержит NUL/CR/LF;
    ///   для входа без управляющих символов POSIX-shell unquote возвращает
    ///   исходную строку; пустой вход даёт `''`.
    /// - Errors: `Nul`, `Newline`, `IllegalChar(c)` для управляющих символов.
    pub fn quote(path: &str) -> Result<String, ScpError> {
        let mut quotes = 0usize;
        for c in path.chars() {
            if c == '\0' {
                return Err(ScpError::Nul);
            }
            if c == '\n' || c == '\r' {
                return Err(ScpError::Newline);
            }
            if c.is_control() {
                return Err(ScpError::IllegalChar(c));
            }
            if c == '\'' {
                quotes += 1;
            }
        }
        if path.is_empty() {
            return Ok("''".into());
        }
        let mut out = String::with_capacity(path.len() + quotes * 3 + 2);
        if path.is_ascii() {
            Self::write_quoted_ascii(path.as_bytes(), &mut out);
        } else {
            Self::write_quoted(path, &mut out);
        }
        Ok(out)
    }

    pub(super) fn write_quoted_ascii<S: ByteSink>(bytes: &[u8], out: &mut S) {
        if bytes.is_empty() {
            out.push_byte(b'\'');
            out.push_byte(b'\'');
            return;
        }
        if bytes.iter().all(|&b| is_safe_shell_byte(b)) {
            for &b in bytes {
                out.push_byte(b);
            }
            return;
        }
        out.push_byte(b'\'');
        for &b in bytes {
            if b == b'\'' {
                out.push_byte(b'\'');
                out.push_byte(b'\\');
                out.push_byte(b'\'');
                out.push_byte(b'\'');
            } else {
                out.push_byte(b);
            }
        }
        out.push_byte(b'\'');
    }

    pub(super) fn write_quoted<S: StrSink>(path: &str, out: &mut S) {
        if path.bytes().all(is_safe_shell_byte) {
            out.push_str(path);
            return;
        }
        out.push_str("'");
        let bytes = path.as_bytes();
        let mut start = 0usize;
        let mut i = 0usize;
        while i < bytes.len() {
            if let Some(&b) = bytes.get(i) {
                if b == b'\'' {
                    if let Some(chunk) = path.get(start..i) {
                        out.push_str(chunk);
                    }
                    out.push_str("'\\''");
                    start = i + 1;
                }
            }
            i += 1;
        }
        if let Some(tail) = path.get(start..) {
            out.push_str(tail);
        }
        out.push_str("'");
    }

    fn command(remote: &str, flag: &str, preserve: bool) -> Result<String, ScpError> {
        let raw = if remote.starts_with('-') {
            format!("./{remote}")
        } else {
            remote.to_string()
        };
        let p = Self::quote(&raw)?;
        if preserve {
            Ok(format!("scp -p {flag} {p}"))
        } else {
            Ok(format!("scp {flag} {p}"))
        }
    }

    /// Строит команду приёма `scp [-p] -t <path>`.
    ///
    /// Если `remote` начинается с `-`, путь получает префикс `./` до
    /// экранирования, чтобы его нельзя было принять за опцию.
    ///
    /// # Contracts
    /// - Requires: произвольные `remote` и `preserve`.
    /// - Ensures: при `Ok` команда начинается с `scp `, содержит `-t` и
    ///   экранированный путь; ведущий дефис пути нейтрализован префиксом `./`.
    /// - Errors: ошибки экранирования [`ScpWire::quote`].
    pub fn sink_command(remote: &str, preserve: bool) -> Result<String, ScpError> {
        Self::command(remote, "-t", preserve)
    }

    /// Строит команду передачи `scp [-p] -f <path>`.
    ///
    /// Если `remote` начинается с `-`, путь получает префикс `./` до
    /// экранирования, чтобы его нельзя было принять за опцию.
    ///
    /// # Contracts
    /// - Requires: произвольные `remote` и `preserve`.
    /// - Ensures: при `Ok` команда начинается с `scp `, содержит `-f` и
    ///   экранированный путь; ведущий дефис пути нейтрализован префиксом `./`.
    /// - Errors: ошибки экранирования [`ScpWire::quote`].
    pub fn source_command(remote: &str, preserve: bool) -> Result<String, ScpError> {
        Self::command(remote, "-f", preserve)
    }

    /// Строит строку `T<mtime> 0 <atime> 0` (микросекунды не передаются).
    ///
    /// # Contracts
    /// - Requires: любые `mtime` и `atime`.
    /// - Ensures: результат соответствует формату `T{mtime} 0 {atime} 0` и не
    ///   содержит перевода строки/завершающего `\n`.
    /// - Errors: не возвращает ошибок.
    pub fn times_command(mtime: i64, atime: i64) -> String {
        format!("T{mtime} 0 {atime} 0")
    }

    /// Строит канонический заголовок `C<mode:04o> <size> <name>`.
    ///
    /// `mode` проверяется на `1..=0o7777`, имя — той же политикой, что и в
    /// [`ScpHeader::parse`]: непустое, не `.`/`..`, без `/` и `\`, без
    /// управляющих символов и NUL/CR/LF; печатные не-ASCII допустимы.
    ///
    /// # Contracts
    /// - Requires: произвольные `mode`, `size`, `name`.
    /// - Ensures: при `Ok` возвращён заголовок из одной строки без NUL/CR/LF,
    ///   который [`ScpHeader::parse`] разбирает обратно в те же поля.
    /// - Errors: `BadMode` при `mode == 0` или `mode > 0o7777`; ошибки
    ///   валидации имени (`EmptyName`, `Traversal`, `Nul`, `Newline`,
    ///   `IllegalChar`).
    pub fn put_command(mode: u32, size: u64, name: &str) -> Result<String, ScpError> {
        if mode == 0 || mode > 0o7777 {
            return Err(ScpError::BadMode);
        }
        valid_name(name)?;
        Ok(format!("C{mode:04o} {size} {name}"))
    }

    /// Интерпретирует байт подтверждения SCP.
    ///
    /// # Contracts
    /// - Requires: любой байт `byte`.
    /// - Ensures: `0x00` -> `None` (успех), `0x01` -> `Some("warning")`,
    ///   любой другой -> `Some("fatal")`.
    /// - Errors: не возвращает ошибок.
    pub fn ack_meaning(byte: u8) -> Option<String> {
        match byte {
            0x00 => None,
            0x01 => Some("warning".into()),
            _ => Some("fatal".into()),
        }
    }
}

#[cfg(test)]
mod scp_props;
#[cfg(kani)]
mod scp_kani;
