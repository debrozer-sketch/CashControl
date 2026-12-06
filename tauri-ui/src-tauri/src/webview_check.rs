// Проверка установленного WebView2 Runtime (общая для CashControl и cc-dbui).
// Читается значение pv из реестра через reg.exe — без новых зависимостей.

#[cfg(windows)]
const WEBVIEW2_GUID: &str = "{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}";

#[cfg(windows)]
fn reg_pv(key_path: &str) -> Option<String> {
    use std::os::windows::process::CommandExt;
    let out = std::process::Command::new("reg")
        .args(["query", key_path, "/v", "pv"])
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    // Строка вида: "    pv    REG_SZ    120.0.2210.61"
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        if parts.next() == Some("pv") {
            let val = parts.next_back().unwrap_or("");
            let val = val.trim();
            if !val.is_empty() && val != "0.0.0.0" {
                return Some(val.to_string());
            }
        }
    }
    None
}

#[cfg(windows)]
pub fn ensure_webview2_runtime() -> bool {
    let roots = [
        r"HKLM\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients",
        r"HKLM\SOFTWARE\Microsoft\EdgeUpdate\Clients",
        r"HKCU\Software\Microsoft\EdgeUpdate\Clients",
    ];
    roots
        .iter()
        .any(|r| reg_pv(&format!("{r}\\{WEBVIEW2_GUID}")).is_some())
}

#[cfg(windows)]
pub fn show_webview2_missing_dialog(product: &str) {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBoxW(hwnd: isize, text: *const u16, caption: *const u16, utype: u32) -> i32;
    }
    let text: Vec<u16> = format!(
        "{product}\n\nНе установлен Microsoft Edge WebView2 Runtime.\n\
         Установите «Evergreen Standalone Installer» с сайта Microsoft:\n\
         https://developer.microsoft.com/microsoft-edge/webview2/\n\n\
         Приложение будет закрыто."
    )
    .encode_utf16()
    .chain(std::iter::once(0))
    .collect();
    let caption: Vec<u16> = "CashControl 4"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        MessageBoxW(0, text.as_ptr(), caption.as_ptr(), 0x10); // MB_ICONERROR
    }
}

#[cfg(not(windows))]
pub fn ensure_webview2_runtime() -> bool {
    true
}

#[cfg(not(windows))]
pub fn show_webview2_missing_dialog(_product: &str) {}
