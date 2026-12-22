#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScpHeader {
    pub mode: u32,
    pub size: u64,
    pub name: String,
}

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
        if c.is_control() || !c.is_ascii() {
            return Err(ScpError::IllegalChar(c));
        }
    }
    Ok(())
}

impl ScpHeader {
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
        if mode_s.is_empty()
            || mode_s.len() > 4
            || !mode_s.bytes().all(|b| (b'0'..=b'7').contains(&b))
        {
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

pub struct ScpWire;

impl ScpWire {
    pub fn quote(path: &str) -> Result<String, ScpError> {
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
        }
        let safe = path
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c));
        if path.is_empty() {
            return Ok("''".into());
        }
        if safe {
            return Ok(path.to_string());
        }
        Ok(format!("'{}'", path.replace('\'', r"'\''")))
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

    pub fn sink_command(remote: &str, preserve: bool) -> Result<String, ScpError> {
        Self::command(remote, "-t", preserve)
    }

    pub fn source_command(remote: &str, preserve: bool) -> Result<String, ScpError> {
        Self::command(remote, "-f", preserve)
    }

    pub fn times_command(mtime: i64, atime: i64) -> String {
        format!("T{mtime} 0 {atime} 0")
    }

    pub fn put_command(mode: u32, size: u64, name: &str) -> Result<String, ScpError> {
        if mode == 0 || mode > 0o7777 {
            return Err(ScpError::BadMode);
        }
        valid_name(name)?;
        Ok(format!("C{mode:04o} {size} {name}"))
    }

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
