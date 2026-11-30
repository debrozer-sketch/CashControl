//! Виртуальная клавиатура кассы (паритет virtual_keyboard.py v3).
//!
//! Окно оператора с кнопками раскладки; клик шлёт `xdotool key` по SSH
//! на кассу (DISPLAY=:0). Раскладки — JSON в data/keyboard_layouts/,
//! подбор по модели клавиатуры из XML (localizedName) — нормализация
//! + алиасы + нечёткое сравнение, как в v3.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::logging;

/// (rows, cols, отображаемое имя) — паритет LAYOUTS v3.
pub const LAYOUTS: &[(&str, usize, usize, &str)] = &[
    ("csi_hengyu_s84e", 7, 12, "CSI Hengyu S84E"),
    ("vioteh_kb66", 6, 11, "Vioteh KB66"),
    ("hengyu_s78d", 6, 13, "Hengyu S78D"),
    ("hengyu_s78a", 6, 13, "Hengyu S78A"),
];

/// Нормализованные фрагменты localizedName → stem раскладки.
const LAYOUT_ALIASES: &[(&str, &str)] = &[
    ("csikeys84", "csi_hengyu_s84e"),
    ("csikeys84e", "csi_hengyu_s84e"),
    ("s84e", "csi_hengyu_s84e"),
    ("s84", "csi_hengyu_s84e"),
    ("hengyus84", "csi_hengyu_s84e"),
    ("kb66", "vioteh_kb66"),
    ("vioteh", "vioteh_kb66"),
    ("s78d", "hengyu_s78d"),
    ("s78", "hengyu_s78d"),
    ("s78a", "hengyu_s78a"),
    ("hengyus78a", "hengyu_s78a"),
];

/// Внутренние имена клавиш → имена xdotool (паритет XDOTOOL_KEYMAP).
fn xdotool_key(name: &str) -> String {
    match name {
        "Space" => "space".into(),
        "Backspace" => "BackSpace".into(),
        "Tab" => "Tab".into(),
        "Enter" => "Return".into(),
        "Esc" => "Escape".into(),
        "Delete" => "Delete".into(),
        "Insert" => "Insert".into(),
        "Home" => "Home".into(),
        "End" => "End".into(),
        "PageUp" => "Page_Up".into(),
        "PageDown" => "Page_Down".into(),
        "Num+" => "KP_Add".into(),
        "Num-" => "KP_Subtract".into(),
        "Num*" => "KP_Multiply".into(),
        "Num/" => "KP_Divide".into(),
        "NumEnter" => "KP_Enter".into(),
        "[" => "bracketleft".into(),
        "]" => "bracketright".into(),
        "{" => "braceleft".into(),
        "}" => "braceright".into(),
        "=" => "equal".into(),
        "+" => "plus".into(),
        "-" => "minus".into(),
        "_" => "underscore".into(),
        ";" => "semicolon".into(),
        ":" => "colon".into(),
        "'" => "apostrophe".into(),
        "\"" => "quotedbl".into(),
        "`" => "grave".into(),
        "~" => "asciitilde".into(),
        "\\" => "backslash".into(),
        "|" => "bar".into(),
        "," => "comma".into(),
        "." => "period".into(),
        "/" => "slash".into(),
        "<" => "less".into(),
        ">" => "greater".into(),
        "?" => "question".into(),
        "!" => "exclam".into(),
        "@" => "at".into(),
        "#" => "numbersign".into(),
        "$" => "dollar".into(),
        "%" => "percent".into(),
        "^" => "asciicircum".into(),
        "&" => "ampersand".into(),
        "*" => "asterisk".into(),
        "(" => "parenleft".into(),
        ")" => "parenright".into(),
        other => other.to_lowercase(),
    }
}

/// Строка «Ctrl+Alt+Delete» → `DISPLAY=:0 xdotool key --clearmodifiers …`.
pub fn build_xdotool_cmd(key_seq: &str) -> Option<String> {
    if key_seq.trim().is_empty() {
        return None;
    }
    let mut modifiers = vec![];
    let mut main_key = None;
    for part in key_seq.split('+') {
        match part.trim() {
            "Ctrl" => modifiers.push("Control"),
            "Alt" => modifiers.push("Alt"),
            "Shift" => modifiers.push("Shift"),
            "Win" => modifiers.push("Super"),
            p => main_key = Some(xdotool_key(p)),
        }
    }
    let main_key = main_key?;
    let mut parts: Vec<&str> = modifiers;
    parts.push(&main_key);
    Some(format!(
        "DISPLAY=:0 xdotool key --clearmodifiers {}",
        parts.join("+")
    ))
}

fn layouts_dir() -> PathBuf {
    crate::paths::data_dir().join("keyboard_layouts")
}

fn normalize(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect()
}

/// Подбор раскладки по модели клавиатуры (localizedName). None — нет
/// совпадения (в окне оператора выбирается вручную).
pub fn find_layout_for_keyboard(model: &str) -> Option<&'static str> {
    if model.is_empty() {
        return None;
    }
    let normalized = normalize(model);
    // 1. Алиас: самое длинное вхождение.
    let best_alias = LAYOUT_ALIASES
        .iter()
        .filter(|(f, _)| normalized.contains(f))
        .max_by_key(|(f, _)| f.len())
        .map(|(_, stem)| *stem);
    if let Some(stem) = best_alias {
        return Some(stem);
    }
    // 2. Точное/нечёткое сравнение с именами файлов.
    let mut best: Option<&str> = None;
    for (stem, _, _, _) in LAYOUTS {
        let clean = normalize(stem);
        if normalized == clean {
            return Some(stem);
        }
        if (clean.contains(&normalized) || normalized.contains(&clean))
            && best.is_none_or(|b| normalize(b).len() < clean.len())
        {
            best = Some(stem);
        }
    }
    if best.is_none() {
        logging::warn("keyboard", &format!("нет раскладки для «{model}»"));
    }
    best
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct KeyBtn {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub action: String,
}

/// Отображаемое имя раскладки; используется тестами и внешним UI.
#[allow(dead_code)]
pub fn layout_display_name(stem: &str) -> &'static str {
    LAYOUTS
        .iter()
        .find(|(s, _, _, _)| *s == stem)
        .map(|(_, _, _, n)| *n)
        .unwrap_or("Клавиатура")
}

pub fn load_layout(stem: &str) -> Vec<KeyBtn> {
    let (_, rows, cols, _) = LAYOUTS
        .iter()
        .find(|(s, _, _, _)| *s == stem)
        .copied()
        .unwrap_or((stem, 7, 8, ""));
    let path = layouts_dir().join(format!("{stem}.json"));
    if let Ok(text) = std::fs::read_to_string(&path) {
        if let Ok(buttons) = serde_json::from_str::<Vec<KeyBtn>>(&text) {
            return buttons;
        }
        logging::error("keyboard", &format!("битая раскладка: {}", path.display()));
    }
    // Пустая сетка: оператор настраивает через редактор.
    (0..rows * cols)
        .map(|i| KeyBtn {
            name: format!("btn_{i}"),
            text: String::new(),
            action: String::new(),
        })
        .collect()
}

pub fn save_layout(stem: &str, buttons: &[KeyBtn]) -> Result<(), String> {
    let dir = layouts_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!("{stem}.json"));
    let body = serde_json::to_string_pretty(buttons).map_err(|e| e.to_string())?;
    std::fs::write(&path, body).map_err(|e| e.to_string())?;
    logging::info(
        "keyboard",
        &format!("раскладка сохранена: {}", path.display()),
    );
    Ok(())
}
