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

#[derive(Clone, Copy)]
pub(super) enum Violation {
    EmptySegment,
    Traversal,
    TrailingDotOrSpace,
    ReservedName,
    IllegalChar(char),
}

pub(super) enum VisitError<'a> {
    Empty,
    Absolute,
    Segment(&'a [u8], Violation),
}

fn is_dot_or_dotdot(bytes: &[u8]) -> bool {
    matches!(bytes, [b'.'] | [b'.', b'.'])
}

fn reserved_name(bytes: &[u8]) -> bool {
    let (a, b, c) = match bytes {
        [a, b, c, ..] => (a.to_ascii_uppercase(), b.to_ascii_uppercase(), c.to_ascii_uppercase()),
        _ => return false,
    };
    let at_end_or_dot = matches!(bytes.get(3), None | Some(b'.'));
    let starts_with = |x: u8, y: u8, z: u8| a == x && b == y && c == z;
    if starts_with(b'C', b'O', b'N')
        || starts_with(b'P', b'R', b'N')
        || starts_with(b'A', b'U', b'X')
        || starts_with(b'N', b'U', b'L')
    {
        return at_end_or_dot;
    }
    if starts_with(b'C', b'O', b'M') || starts_with(b'L', b'P', b'T') {
        if let Some(&d) = bytes.get(3) {
            if (b'1'..=b'9').contains(&d) {
                return matches!(bytes.get(4), None | Some(b'.'));
            }
        }
    }
    false
}

const C1_CONTROLS: [char; 32] = [
    '\u{80}', '\u{81}', '\u{82}', '\u{83}', '\u{84}', '\u{85}', '\u{86}', '\u{87}',
    '\u{88}', '\u{89}', '\u{8a}', '\u{8b}', '\u{8c}', '\u{8d}', '\u{8e}', '\u{8f}',
    '\u{90}', '\u{91}', '\u{92}', '\u{93}', '\u{94}', '\u{95}', '\u{96}', '\u{97}',
    '\u{98}', '\u{99}', '\u{9a}', '\u{9b}', '\u{9c}', '\u{9d}', '\u{9e}', '\u{9f}',
];

fn illegal_at(bytes: &[u8], i: usize) -> Option<char> {
    let b = match bytes.get(i) {
        Some(&b) => b,
        None => return None,
    };
    if b < 0x20
        || b == 0x7f
        || matches!(b, b'<' | b'>' | b':' | b'"' | b'|' | b'?' | b'*')
    {
        return Some(b as char);
    }
    if b == 0xc2 {
        if let Some(&next) = bytes.get(i.saturating_add(1)) {
            if (0x80..=0x9f).contains(&next) {
                let idx = usize::from(next.wrapping_sub(0x80));
                if let Some(&ch) = C1_CONTROLS.get(idx) {
                    return Some(ch);
                }
            }
        }
    }
    None
}

fn check_segment_shape(bytes: &[u8]) -> Result<(), Violation> {
    if bytes.is_empty() {
        return Err(Violation::EmptySegment);
    }
    if is_dot_or_dotdot(bytes) {
        return Err(Violation::Traversal);
    }
    if matches!(bytes.last(), Some(b'.') | Some(b' ')) {
        return Err(Violation::TrailingDotOrSpace);
    }
    if reserved_name(bytes) {
        return Err(Violation::ReservedName);
    }
    Ok(())
}

pub(super) fn visit_segment_ranges<'a, F>(
    bytes: &'a [u8],
    mut visit: F,
) -> Result<(), VisitError<'a>>
where
    F: FnMut(&'a [u8]),
{
    if bytes.is_empty() {
        return Err(VisitError::Empty);
    }
    if matches!(bytes.first(), Some(b'/') | Some(b'\\')) {
        return Err(VisitError::Absolute);
    }
    let mut count = 0usize;
    let mut start = 0usize;
    let mut i = 0usize;
    let mut first_illegal: Option<char> = None;
    while i <= bytes.len() {
        let is_sep = matches!(bytes.get(i), Some(b'/') | Some(b'\\'));
        if i == bytes.len() || is_sep {
            let seg = match bytes.get(start..i) {
                Some(seg) => seg,
                None => return Err(VisitError::Segment(&[], Violation::EmptySegment)),
            };
            if let Err(v) = check_segment_shape(seg) {
                return Err(VisitError::Segment(seg, v));
            }
            if let Some(c) = first_illegal {
                return Err(VisitError::Segment(seg, Violation::IllegalChar(c)));
            }
            visit(seg);
            count = count.saturating_add(1);
            first_illegal = None;
            start = i.saturating_add(1);
        } else if first_illegal.is_none() {
            if let Some(c) = illegal_at(bytes, i) {
                first_illegal = Some(c);
            }
        }
        i = i.saturating_add(1);
    }
    if count == 0 {
        return Err(VisitError::Empty);
    }
    Ok(())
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
        let mut segments = Vec::new();
        let parsed = visit_segment_ranges(rel.as_bytes(), |seg| {
            if let Ok(seg) = core::str::from_utf8(seg) {
                segments.push(seg.to_string());
            }
        });
        match parsed {
            Ok(()) => {
                if segments.is_empty() {
                    return Err(PathError::Empty);
                }
                Ok(Self { segments })
            }
            Err(VisitError::Empty) => Err(PathError::Empty),
            Err(VisitError::Absolute) => Err(PathError::Absolute),
            Err(VisitError::Segment(_, Violation::EmptySegment)) => Err(PathError::EmptySegment),
            Err(VisitError::Segment(_, Violation::Traversal)) => Err(PathError::Traversal),
            Err(VisitError::Segment(_, Violation::TrailingDotOrSpace)) => {
                Err(PathError::TrailingDotOrSpace)
            }
            Err(VisitError::Segment(seg, Violation::ReservedName)) => {
                let name = core::str::from_utf8(seg).unwrap_or("").to_string();
                Err(PathError::ReservedName(name))
            }
            Err(VisitError::Segment(_, Violation::IllegalChar(c))) => Err(PathError::IllegalChar(c)),
        }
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
