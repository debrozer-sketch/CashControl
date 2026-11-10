//! Декодер PTY: utf-8 с межчанковым хвостом, fallback cp1251.
//!
//! Байт-паритет core/pty.py::_decode: обрыв «unexpected end of data»
//! ИЛИ похожий на незавершённый multibyte хвост — держится до
//! следующего чанка; иная ошибка — cp1251 с replace; на закрытии хвост
//! флашится (фикс дефекта PtyStream, который терял хвост).

/// Декодер потока байт в текст (аккумулятор хвоста).
#[derive(Default)]
pub struct PtyDecoder {
    partial: Vec<u8>,
}

/// Похожее на незавершённый multibyte utf-8 начало на конце чанка:
/// ведущий байт 0xC2..=0xF4 + только continuation-байты (покрывает
/// 2-байтовую кириллицу 0xd0/0xd1).
fn is_truncated_tail(data: &[u8], start: usize) -> bool {
    let tail = &data[start..];
    if tail.is_empty() {
        return false;
    }
    let (lead, rest) = (tail[0], &tail[1..]);
    if !(0xC2..=0xF4).contains(&lead) {
        return false;
    }
    rest.iter().all(|b| (0x80..=0xBF).contains(b))
}

impl PtyDecoder {
    /// Декодировать чанк.
    pub fn push(&mut self, data: &[u8]) -> String {
        let mut joined = std::mem::take(&mut self.partial);
        if !data.is_empty() {
            joined.extend_from_slice(data);
        }
        if joined.is_empty() {
            return String::new();
        }
        match std::str::from_utf8(&joined) {
            Ok(text) => text.to_string(),
            Err(err) => {
                let start = err.valid_up_to();
                let unexpected_end = err.error_len().is_none();
                if unexpected_end || is_truncated_tail(&joined, start) {
                    // Хвост — незавершённая последовательность (разрыв на
                    // границе чанка): ждём продолжение в следующем чанке.
                    self.partial = joined[start..].to_vec();
                    String::from_utf8_lossy(&joined[..start]).into_owned()
                } else {
                    // Некорректная последовательность: cp1251 с replace.
                    let (text, _, _) = encoding_rs::WINDOWS_1251.decode(&joined);
                    text.into_owned()
                }
            }
        }
    }

    /// Флаш хвоста на закрытии: недоконченный multibyte читается
    /// cp1251 (улучшение: PtyStream терял хвост).
    pub fn flush(&mut self) -> Option<String> {
        let partial = std::mem::take(&mut self.partial);
        if partial.is_empty() {
            return None;
        }
        let (text, _, _) = encoding_rs::WINDOWS_1251.decode(&partial);
        Some(text.into_owned())
    }
}
