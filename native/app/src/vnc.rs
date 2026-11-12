//! VNC-сервис вкладки: команда x11vnc (паритет _x11vnc_cmd из
//! src/cashcontrol/builtin/vnc/vnc_protocol.py), маппинг глубины и
//! keysym для Slint-событий.

use cc_core::vnc::Depth;

/// Команда запуска x11vnc на порту. Порт подставляется: и встроенный
/// просмотр, и внешний клиент идут на один порт. Паритет python.
pub fn x11vnc_cmd(port: u16) -> String {
    format!(
        "X11VNC=$(which x11vnc 2>/dev/null \
         || ls /usr/local/bin/x11vnc /usr/bin/x11vnc 2>/dev/null | head -1); \
         [ -z \"$X11VNC\" ] && exit 1; \
         DISP=$(w -h 2>/dev/null | awk '{{print $3}}' | grep -m1 ^: || echo :0); \
         sudo killall x11vnc 2>/dev/null; sleep 0.3; \
         nohup \"$X11VNC\" -display \"$DISP\" -forever -shared -bg \
         -listen 0.0.0.0 -rfbport {port} -nopw \
         -noxdamage -noxrecord -noxfixes -nojumpscroll 2>&1 | head -5; \
         sleep 0.7;"
    )
}

/// Код кнопки глубины UI → формат ядра.
pub fn depth_from_code(code: i32) -> Depth {
    match code {
        0 => Depth::Bpp8,
        1 => Depth::Bpp16,
        _ => Depth::Bpp32,
    }
}

/// Slint KeyEvent.text → X keysym. Базовый набор: latin-1 и служебные.
pub fn keysym_for(text: &str) -> u32 {
    match text {
        "\r" | "\n" => 0xFF0D,      // Return
        "\u{8}" => 0xFF08,          // BackSpace
        "\t" => 0xFF09,             // Tab
        "\u{1b}" => 0xFF1B,         // Escape
        "\u{7f}" => 0xFFFF,         // Delete
        "\u{1b}[A" => 0xFF52,       // Up
        "\u{1b}[B" => 0xFF54,       // Down
        "\u{1b}[C" => 0xFF53,       // Right
        "\u{1b}[D" => 0xFF51,       // Left
        "\u{1b}[H" => 0xFF50,       // Home
        "\u{1b}[F" => 0xFF57,       // End
        other => {
            let mut chars = other.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => {
                    let code = c as u32;
                    if (0x20..=0xFF).contains(&code) {
                        code
                    } else if code > 0xFF {
                        0x0100_0000 | code
                    } else {
                        0
                    }
                }
                _ => 0,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_x11vnc_cmd_parts() {
        let c = x11vnc_cmd(5900);
        assert!(c.contains("-rfbport 5900"));
        assert!(c.contains("killall x11vnc"));
        assert!(c.contains("nohup"));
        assert!(c.contains("-nopw"));
        assert!(c.contains("-forever"));
    }

    #[test]
    fn test_depth_mapping() {
        assert!(matches!(depth_from_code(0), Depth::Bpp8));
        assert!(matches!(depth_from_code(1), Depth::Bpp16));
        assert!(matches!(depth_from_code(2), Depth::Bpp32));
        assert!(matches!(depth_from_code(9), Depth::Bpp32));
    }

    #[test]
    fn test_keysym_basic() {
        assert_eq!(keysym_for("a"), 0x61);
        assert_eq!(keysym_for("A"), 0x41);
        assert_eq!(keysym_for("5"), 0x35);
        assert_eq!(keysym_for("\r"), 0xFF0D);
        assert_eq!(keysym_for("\n"), 0xFF0D);
        assert_eq!(keysym_for("\u{8}"), 0xFF08);
        assert_eq!(keysym_for("\t"), 0xFF09);
        assert_eq!(keysym_for("\u{1b}"), 0xFF1B);
        assert_eq!(keysym_for("\u{1b}[A"), 0xFF52);
        // Символы вне latin-1 — с флагом 0x01000000 (паритет python).
        assert_eq!(keysym_for("ё"), 0x0100_0000 | 0x451);
        assert_eq!(keysym_for(""), 0);
        assert_eq!(keysym_for("ab"), 0);
    }
}
