/// Проверенный относительный путь по лексической политике Windows.
///
/// Проверка не зависит от `std::path` и ОС и не обращается к файловой
/// системе. Отклоняются: пустой путь, абсолютные пути (ведущий `/` или `\`),
/// пустые сегменты, `.` и `..`, сегменты с точкой или пробелом в конце,
/// зарезервированные имена устройств Windows до первой точки без учёта
/// регистра (`CON`, `PRN`, `AUX`, `NUL`, `COM1`..`COM9`, `LPT1`..`LPT9`),
/// управляющие символы и `<>:"|?*`. Прочие печатные не-ASCII символы
/// допустимы. Разделители сегментов — `/` и `\`.
///
/// # Contracts
/// - Requires: создаётся через [`SafeRelPath::parse`].
/// - Ensures: `segments()` непуст; каждый сегмент непуст, не `.`/`..`, не
///   содержит `/`, `\`, управляющих символов и `<>:"|?*`, не оканчивается
///   точкой или пробелом, не является зарезервированным именем Windows.
/// - Errors: не применимо.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SafeRelPath {
    segments: Vec<String>,
}

/// Ошибка лексической проверки относительного пути.
///
/// # Contracts
/// - Requires: нет, формируется [`SafeRelPath::parse`].
/// - Ensures: вариант кодирует конкретное нарушение политики пути.
/// - Errors: не применимо (это тип ошибки).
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

fn reserved_name(seg: &str) -> bool {
    let bytes = seg.as_bytes();
    let mut end = bytes.len();
    let mut i = 0usize;
    while i < bytes.len() {
        if let Some(&b) = bytes.get(i) {
            if b == b'.' {
                end = i;
                break;
            }
        }
        i += 1;
    }
    match bytes.get(..end) {
        Some([a, b, c]) => {
            let (a, b, c) =
                (a.to_ascii_uppercase(), b.to_ascii_uppercase(), c.to_ascii_uppercase());
            (a == b'C' && b == b'O' && c == b'N')
                || (a == b'P' && b == b'R' && c == b'N')
                || (a == b'A' && b == b'U' && c == b'X')
                || (a == b'N' && b == b'U' && c == b'L')
        }
        Some([a, b, c, d]) => {
            let (a, b, c) =
                (a.to_ascii_uppercase(), b.to_ascii_uppercase(), c.to_ascii_uppercase());
            ((a == b'C' && b == b'O' && c == b'M') || (a == b'L' && b == b'P' && c == b'T'))
                && *d >= b'1'
                && *d <= b'9'
        }
        _ => false,
    }
}

impl SafeRelPath {
    /// Разбирает относительный путь по лексической политике Windows.
    ///
    /// Путь делится по `/` и `\`. Проверки идут в порядке: `Empty`,
    /// `Absolute` (ведущий `/` или `\`), затем для каждого сегмента
    /// `EmptySegment`, `Traversal` (`.`, `..`), `TrailingDotOrSpace`,
    /// `ReservedName` (база до первой точки без учёта регистра), `IllegalChar`
    /// (управляющие символы и `<>:"|?*`). Файловая система не проверяется;
    /// путь не нормализуется.
    ///
    /// # Contracts
    /// - Requires: произвольная строка `rel`.
    /// - Ensures: при `Ok` все постусловия [`SafeRelPath`] выполнены;
    ///   `segments().join("/")` соответствует входу (с заменой `\` на `/`).
    /// - Errors: `Empty`, `EmptySegment`, `Absolute`, `Traversal`,
    ///   `TrailingDotOrSpace`, `ReservedName(String)`, `IllegalChar(char)`.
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

    /// Возвращает проверенные сегменты пути в исходном порядке.
    ///
    /// # Contracts
    /// - Requires: `self` получен из [`SafeRelPath::parse`].
    /// - Ensures: срез непуст и каждый элемент удовлетворяет политике пути.
    /// - Errors: не возвращает ошибок.
    pub fn segments(&self) -> &[String] {
        &self.segments
    }
}
