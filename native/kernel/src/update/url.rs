/// Ошибка политики разрешения URL/относительных ссылок.
///
/// # Contracts
/// - Requires: нет, формируется [`join_source`] и [`resolve_item_url`].
/// - Ensures: вариант кодирует пустую ссылку, абсолютный путь, неподдерживаемую
///   схему, UNC-путь или переход https -> http.
/// - Errors: не применимо (это тип ошибки).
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

/// Склеивает базу источника и относительную ссылку.
///
/// База и ссылка обрезаются по краям (`trim`). Ссылка обязана быть
/// относительной: пустая -> `EmptyRel`; начинающаяся с `/` или `\`, либо с
/// буквы диска и `:` (`C:...`) -> `AbsoluteRel`. Если база оканчивается на
/// `.json` и содержит `/` или `\`, берётся префикс до последнего разделителя
/// и добавляется `/` плюс ссылка без ведущих `/`/`\` (эта ветка выполняется
/// до проверки http(s)). Иначе для http(s)-базы (`http://` или `https://`)
/// выполняется конкатенация: база без хвостовых `/` + `/` + ссылка без
/// ведущих `/`. Для локальной базы разделитель выбирается эвристикой:
/// `\`, если база содержит `\` и не содержит `/`, иначе `/`; хвостовые `/` и
/// `\` базы срезаются. Файловая система не проверяется.
///
/// # Contracts
/// - Requires: произвольные строки `base` и `rel`.
/// - Ensures: при `Ok` возвращена склеенная строка; относительная ссылка с
///   ведущим `/`, `\` или буквой диска всегда отклоняется.
/// - Errors: `EmptyRel`, `AbsoluteRel`.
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

/// Разрешает ссылку элемента манифеста относительно базы.
///
/// Ссылка обрезается по краям (`trim`). Пустая -> `EmptyRel`. UNC-пути
/// (`\\...` или `//...`) -> `Unc`. Ссылки `http://`/`https://` (сравнение
/// схемы регистрозависимое, только нижний регистр) возвращаются как есть без
/// ведущих/хвостовых пробелов; переход с `https://`-базы на `http://`-ссылку
/// -> `HttpDowngrade`. Любая другая схема по форме `<alpha><alnum/+/-/.>*:`
/// -> `UnsupportedScheme`. Остальное передаётся в [`join_source`].
///
/// # Contracts
/// - Requires: произвольные строки `base` и `url`.
/// - Ensures: при `Ok` для http(s)-ссылки результат равен `url.trim()`;
///   для относительной — результату [`join_source`].
/// - Errors: `EmptyRel`, `Unc`, `HttpDowngrade`, `UnsupportedScheme`, а также
///   ошибки [`join_source`] (`AbsoluteRel`, `EmptyRel`).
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
