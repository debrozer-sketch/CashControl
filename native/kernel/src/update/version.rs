use std::cmp::Ordering;
use std::fmt;

/// Версия в подмножестве SemVer 2.0.0.
///
/// Поддерживается 1..=3 числовых компонентов ядра (недостающие равны 0),
/// опциональный prerelease из разделённых точками непустых
/// буквенно-цифровых/дефисных идентификаторов (числовые без ведущих нулей,
/// буквенно-цифровые вроде `rc01` допустимы) и build-метаданные.
///
/// `Ord`/`PartialOrd`: сравнение по ядру (major, minor, patch), затем
/// prerelease: релиз больше prerelease; числовые идентификаторы сравниваются
/// по длине и затем лексикографически, буквенно-цифровые — лексикографически,
/// числовой меньше буквенно-цифрового, при равном префиксе короче меньше.
/// Build-метаданные сохраняются в [`Display`](fmt::Display), но игнорируются
/// в `Ord`/`Eq`. `Display` печатает ровно `major.minor.patch` с `-pre` и
/// `+build` при наличии.
///
/// # Contracts
/// - Requires: конструируется через [`Version::parse`].
/// - Ensures: поля `major`/`minor`/`patch` валидны, `pre`/`build` состоят из
///   допустимых идентификаторов.
/// - Errors: не применимо.
#[derive(Debug, Clone)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pre: Vec<String>,
    build: Vec<String>,
}

/// Ошибка разбора версии.
///
/// # Contracts
/// - Requires: нет, формируется [`Version::parse`].
/// - Ensures: вариант кодирует пустой ввод, лишние компоненты ядра,
///   некорректный номер, prerelease или build.
/// - Errors: не применимо (это тип ошибки).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VersionError {
    Empty,
    TooManyComponents,
    BadNumber(String),
    BadPrerelease(String),
    BadBuild(String),
}

impl fmt::Display for VersionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VersionError::Empty => write!(f, "пустая версия"),
            VersionError::TooManyComponents => write!(f, "больше трёх числовых компонентов"),
            VersionError::BadNumber(s) => write!(f, "некорректный номер: {s}"),
            VersionError::BadPrerelease(s) => write!(f, "некорректный prerelease: {s}"),
            VersionError::BadBuild(s) => write!(f, "некорректный build: {s}"),
        }
    }
}

impl std::error::Error for VersionError {}

fn is_numeric_id(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn is_pre_id(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn parse_ids(raw: &str, what: &str) -> Result<Vec<String>, VersionError> {
    if raw.is_empty() {
        return Err(if what == "pre" {
            VersionError::BadPrerelease(String::new())
        } else {
            VersionError::BadBuild(String::new())
        });
    }
    let ids: Vec<String> = raw.split('.').map(|s| s.to_string()).collect();
    for id in &ids {
        if !is_pre_id(id) {
            return Err(if what == "pre" {
                VersionError::BadPrerelease(id.clone())
            } else {
                VersionError::BadBuild(id.clone())
            });
        }
        if what == "pre" && is_numeric_id(id) && id.len() > 1 && id.starts_with('0') {
            return Err(VersionError::BadPrerelease(id.clone()));
        }
    }
    Ok(ids)
}

impl Version {
    /// Разбирает версию в подмножестве SemVer 2.0.0.
    ///
    /// Вход обрезается по краям (`trim`). Пустой вход -> `Empty`. Сначала
    /// отделяется build после первого `+` (пустой или с пустыми
    /// идентификаторами -> `BadBuild`), затем prerelease после первого `-` в
    /// оставшейся части (пустой или с пустыми идентификаторами ->
    /// `BadPrerelease`). Идентификатор prerelease/build: непустой, только
    /// ASCII alnum и `-`; для prerelease чисто числовой идентификатор длиннее
    /// одного символа не может начинаться с `0` (`01` запрещён, `rc01`
    /// допустим). Ядро: 1..=3 компонента через `.`; пустой или нечисловой
    /// компонент -> `BadNumber`; переполнение `u64` -> `BadNumber`; больше 3
    /// компонентов -> `TooManyComponents`; недостающие компоненты = 0.
    ///
    /// # Contracts
    /// - Requires: произвольная строка `v`.
    /// - Ensures: при `Ok` получена валидированная `Version`; для валидного
    ///   входа `parse(v.to_string()) == Ok(v)` (с точностью до нормализации
    ///   недостающих компонентов и пробелов).
    /// - Errors: `Empty`, `TooManyComponents`, `BadNumber(String)`,
    ///   `BadPrerelease(String)`, `BadBuild(String)`.
    pub fn parse(v: &str) -> Result<Self, VersionError> {
        let s = v.trim();
        if s.is_empty() {
            return Err(VersionError::Empty);
        }
        let (without_build, build) = match s.split_once('+') {
            Some((left, b)) => (left, Some(parse_ids(b, "build")?)),
            None => (s, None),
        };
        let (core, pre) = match without_build.split_once('-') {
            Some((c, p)) => (c, Some(parse_ids(p, "pre")?)),
            None => (without_build, None),
        };
        let parts: Vec<&str> = core.split('.').collect();
        if parts.is_empty() || parts.len() > 3 {
            return Err(VersionError::TooManyComponents);
        }
        let (mut major, mut minor, mut patch) = (0u64, 0u64, 0u64);
        for (i, p) in parts.iter().enumerate() {
            if p.is_empty() || !is_numeric_id(p) {
                return Err(VersionError::BadNumber((*p).to_string()));
            }
            let n = p
                .parse::<u64>()
                .map_err(|_| VersionError::BadNumber((*p).to_string()))?;
            match i {
                0 => major = n,
                1 => minor = n,
                _ => patch = n,
            }
        }
        Ok(Self {
            major,
            minor,
            patch,
            pre: pre.unwrap_or_default(),
            build: build.unwrap_or_default(),
        })
    }
}

/// Лексикографический порядок по ядру и prerelease; build игнорируется.
impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| compare_pre(&self.pre, &other.pre))
    }
}

/// Согласован с `Ord`: всегда возвращает `Some`.
impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Равенство по `Ord::cmp`: build-метаданные не учитываются.
impl PartialEq for Version {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Version {}

fn compare_pre(a: &[String], b: &[String]) -> Ordering {
    match (a.is_empty(), b.is_empty()) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        (false, false) => {
            for (x, y) in a.iter().zip(b.iter()) {
                let ox = is_numeric_id(x);
                let oy = is_numeric_id(y);
                let ord = match (ox, oy) {
                    (true, true) => x.len().cmp(&y.len()).then_with(|| x.cmp(y)),
                    (true, false) => Ordering::Less,
                    (false, true) => Ordering::Greater,
                    (false, false) => x.cmp(y),
                };
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            a.len().cmp(&b.len())
        }
    }
}

/// Выводит `major.minor.patch`, затем `-pre` и `+build` при наличии.
impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if !self.pre.is_empty() {
            write!(f, "-{}", self.pre.join("."))?;
        }
        if !self.build.is_empty() {
            write!(f, "+{}", self.build.join("."))?;
        }
        Ok(())
    }
}

/// Проверяет, является ли `next` понижением относительно `cur`.
///
/// # Contracts
/// - Requires: любые валидированные версии `cur` и `next`.
/// - Ensures: результат равен `next < cur` согласно `Ord` (build-метаданные
///   игнорируются, релиз не понижение относительно prerelease той же версии
///   ядра).
/// - Errors: не возвращает ошибок.
pub fn is_downgrade(cur: &Version, next: &Version) -> bool {
    next < cur
}
