#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SafeRelPath {
    segments: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathError {
    Empty,
    EmptySegment,
    Absolute,
    Traversal,
    IllegalChar(char),
    ReservedName(String),
    TrailingDotOrSpace,
}

impl std::fmt::Display for PathError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PathError::Empty => write!(f, "пустой путь"),
            PathError::EmptySegment => write!(f, "пустой сегмент пути"),
            PathError::Absolute => write!(f, "абсолютный путь запрещён"),
            PathError::Traversal => write!(f, "сегмент . или .. запрещён"),
            PathError::IllegalChar(c) => write!(f, "недопустимый символ пути: {c:?}"),
            PathError::ReservedName(s) => write!(f, "зарезервированное имя Windows: {s}"),
            PathError::TrailingDotOrSpace => write!(f, "сегмент оканчивается точкой или пробелом"),
        }
    }
}

impl std::error::Error for PathError {}

const RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

fn reserved_name(seg: &str) -> bool {
    let base = seg.split('.').next().unwrap_or(seg).to_ascii_uppercase();
    RESERVED.contains(&base.as_str())
}

impl SafeRelPath {
    pub fn parse(rel: &str) -> Result<Self, PathError> {
        if rel.is_empty() {
            return Err(PathError::Empty);
        }
        if rel.starts_with('/') || rel.starts_with('\\') {
            return Err(PathError::Absolute);
        }
        let mut segments = Vec::new();
        for seg in rel.split(['/', '\\']) {
            if seg.is_empty() {
                return Err(PathError::EmptySegment);
            }
            if seg == "." || seg == ".." {
                return Err(PathError::Traversal);
            }
            if seg.ends_with('.') || seg.ends_with(' ') {
                return Err(PathError::TrailingDotOrSpace);
            }
            if reserved_name(seg) {
                return Err(PathError::ReservedName(seg.to_string()));
            }
            for c in seg.chars() {
                if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') {
                    return Err(PathError::IllegalChar(c));
                }
            }
            segments.push(seg.to_string());
        }
        if segments.is_empty() {
            return Err(PathError::Empty);
        }
        Ok(Self { segments })
    }

    pub fn segments(&self) -> &[String] {
        &self.segments
    }
}
