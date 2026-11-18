//! constants.py

pub const PAGE_SIZES: [&str; 5] = ["50", "100", "200", "500", "Все"];
pub const LAST20_LABEL: &str = "Последние 20";
pub const HISTORY_LIMIT: usize = 100;
pub const MAX_CONSOLE_ROWS: usize = 500;
/// Потолок режима «Все» (экспорт идёт без этого лимита).
pub const MAX_TABLE_ROWS: usize = 20_000;
/// Пауза перед запросом поиска.
pub const SEARCH_DEBOUNCE_MS: u64 = 350;
/// Ширина/высота панелей и анимация консоли (widget.py).
pub const CONSOLE_HEIGHT: f32 = 300.0;
pub const CONSOLE_ANIM_MS: u64 = 180;
pub const INFO_DEBOUNCE_MS: u64 = 220;
pub const DEFAULT_SIZE_INDEX: usize = 1;

/// Размеры вариантов пагинации для комбобокса: 50/100/200/500/Все/Последние 20.
pub fn size_labels() -> Vec<String> {
    let mut v: Vec<String> = PAGE_SIZES.iter().map(|s| s.to_string()).collect();
    v.push(LAST20_LABEL.to_string());
    v
}
