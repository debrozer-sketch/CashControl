//! Тип кассы из register-modules.xml: паритет xml_keywords
//! (strategies/__init__.py:33-66) + registry resolve/match_substring.
//!
//! Реестр захардкожен по bundled/*.toml (4 типа, алиасы фикс). XML плоский —
//! парсим ручным сканером: значения атрибутов и тексты тегов.

pub const CASH_TYPE_POS: &str = "pos";
pub const CASH_TYPE_SCO: &str = "sco";
pub const CASH_TYPE_SCO3: &str = "sco3";
pub const CASH_TYPE_TOUCH: &str = "touch";

const ALIASES: &[(&str, &str)] = &[
    ("pos", CASH_TYPE_POS),
    ("sco", CASH_TYPE_SCO),
    ("selfcheckout", CASH_TYPE_SCO),
    ("self_checkout", CASH_TYPE_SCO),
    ("sco3", CASH_TYPE_SCO3),
    ("sco_v3", CASH_TYPE_SCO3),
    ("scov3", CASH_TYPE_SCO3),
    ("touch", CASH_TYPE_TOUCH),
];

fn resolve_exact(value: &str) -> Option<&'static str> {
    let lowered = value.trim().to_lowercase();
    ALIASES.iter().find(|(a, _)| *a == lowered).map(|(_, t)| *t)
}

/// Самый длинный алиас (>2 символов), содержащийся в строке — паритет
/// registry.match_substring: «sco_v3» не должен перекрываться «sco».
fn resolve_substring(value: &str) -> Option<&'static str> {
    let lowered = value.trim().to_lowercase();
    let mut best: Option<(&str, &'static str)> = None;
    for (alias, type_id) in ALIASES {
        if alias.len() > 2
            && lowered.contains(alias)
            && best.map(|(b, _)| alias.len() > b.len()).unwrap_or(true)
        {
            best = Some((alias, type_id));
        }
    }
    best.map(|(_, t)| t)
}

/// Разобрать XML: все значения атрибутов (attr="value") и тексты тегов
/// (<tag>text</tag>). Возврат — строка кандидатов на resolve.
fn xml_candidates(xml: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = xml.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            // Найти конец тега.
            let Some(end_rel) = xml[i + 1..].find('>') else {
                break;
            };
            let tag_end = i + 1 + end_rel;
            let tag = &xml[i + 1..tag_end];
            // Атрибуты: attr="value" или attr='value'.
            let tb: Vec<char> = tag.chars().collect();
            let mut j = 0;
            while j < tb.len() {
                if tb[j] == '=' && j + 1 < tb.len() && (tb[j + 1] == '"' || tb[j + 1] == '\'') {
                    let quote = tb[j + 1];
                    let start = j + 2;
                    if let Some(len) = tb[start..].iter().position(|c| *c == quote) {
                        out.push(tb[start..start + len].iter().collect::<String>());
                        j = start + len;
                    }
                }
                j += 1;
            }
            // Текст до следующего '<'.
            let rest = &xml[tag_end + 1..];
            let text_end = rest.find('<').unwrap_or(rest.len());
            let text = rest[..text_end].trim();
            if !text.is_empty() {
                out.push(text.to_string());
            }
            i = tag_end + 1;
        } else {
            i += 1;
        }
    }
    out
}

pub fn resolve_cash_type(xml: &str) -> Option<&'static str> {
    for cand in xml_candidates(xml) {
        if let Some(t) = resolve_exact(&cand) {
            return Some(t);
        }
        if let Some(t) = resolve_substring(&cand) {
            return Some(t);
        }
    }
    None
}

/// productVersion с корневого элемента (паритет _extract_sw_version
/// из collectors/cash_type.py:103).
pub fn extract_sw_version(xml: &str) -> Option<String> {
    let open = xml.find('<')?;
    let end = xml[open..].find('>')? + open;
    let tag = &xml[open + 1..end];
    // ET.get("productVersion") регистрозависим — ищем точно.
    let pos = tag.find("productVersion")?;
    let after = &tag[pos + "productVersion".len()..];
    let eq = after.find('=')?;
    let after = &after[eq + 1..];
    let after = after.trim_start();
    let quote = after.chars().next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let after = &after[1..];
    let close = after.find(quote)?;
    Some(after[..close].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_pos() {
        let xml = r#"<modules productVersion="10.5.1.8"><module name="pos"/></modules>"#;
        assert_eq!(resolve_cash_type(xml), Some("pos"));
        assert_eq!(extract_sw_version(xml).as_deref(), Some("10.5.1.8"));
    }

    #[test]
    fn detects_sco_v3_substring() {
        let xml = r#"<modules><module name="sco_v3_core"/><module name="pos"/></modules>"#;
        assert_eq!(resolve_cash_type(xml), Some("sco3"));
    }

    #[test]
    fn unknown_on_garbage() {
        assert_eq!(resolve_cash_type("<broken"), None);
    }

    #[test]
    fn exact_alias_wins_before_substring() {
        // «self_checkout» точным алиасом; substring не нужен.
        let xml = r#"<modules><module name="self_checkout"/></modules>"#;
        assert_eq!(resolve_cash_type(xml), Some("sco"));
    }
}
