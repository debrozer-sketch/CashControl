#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UrlError {
    EmptyRel,
    AbsoluteRel,
    UnsupportedScheme,
    Unc,
    HttpDowngrade,
}

impl std::fmt::Display for UrlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UrlError::EmptyRel => write!(f, "пустая ссылка"),
            UrlError::AbsoluteRel => write!(f, "абсолютный путь в относительной ссылке"),
            UrlError::UnsupportedScheme => write!(f, "неподдерживаемая схема ссылки"),
            UrlError::Unc => write!(f, "UNC-путь запрещён"),
            UrlError::HttpDowngrade => write!(f, "запрещён переход https -> http"),
        }
    }
}

impl std::error::Error for UrlError {}

fn is_http(s: &str) -> bool {
    s.starts_with("http://") || s.starts_with("https://")
}

fn is_absolute_rel(rel: &str) -> bool {
    rel.starts_with('/')
        || rel.starts_with('\\')
        || matches!(
            (rel.as_bytes().first(), rel.as_bytes().get(1)),
            (Some(a), Some(b':')) if a.is_ascii_alphabetic()
        )
}

fn has_scheme(s: &str) -> bool {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() => {}
        _ => return false,
    }
    for c in chars {
        if c == ':' {
            return true;
        }
        if !(c.is_ascii_alphanumeric() || c == '+' || c == '-' || c == '.') {
            return false;
        }
    }
    false
}

pub fn join_source(base: &str, rel: &str) -> Result<String, UrlError> {
    let b = base.trim();
    let r = rel.trim();
    if r.is_empty() {
        return Err(UrlError::EmptyRel);
    }
    if is_absolute_rel(r) {
        return Err(UrlError::AbsoluteRel);
    }
    if b.ends_with(".json") {
        if let Some(pos) = b.rfind(['/', '\\']) {
            if let Some(prefix) = b.get(..pos) {
                return Ok(format!("{}/{}", prefix, r.trim_start_matches(['/', '\\'])));
            }
        }
    }
    if is_http(b) {
        return Ok(format!(
            "{}/{}",
            b.trim_end_matches('/'),
            r.trim_start_matches('/')
        ));
    }
    let sep = if b.contains('\\') && !b.contains('/') {
        '\\'
    } else {
        '/'
    };
    Ok(format!("{}{}{}", b.trim_end_matches(['/', '\\']), sep, r))
}

pub fn resolve_item_url(base: &str, url: &str) -> Result<String, UrlError> {
    let u = url.trim();
    if u.is_empty() {
        return Err(UrlError::EmptyRel);
    }
    if u.starts_with("\\\\") || u.starts_with("//") {
        return Err(UrlError::Unc);
    }
    if is_http(u) {
        if base.trim().starts_with("https://") && u.starts_with("http://") {
            return Err(UrlError::HttpDowngrade);
        }
        return Ok(u.to_string());
    }
    if has_scheme(u) {
        return Err(UrlError::UnsupportedScheme);
    }
    join_source(base, u)
}
