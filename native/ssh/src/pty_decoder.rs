
#[derive(Default)]
pub struct PtyDecoder {
    partial: Vec<u8>,
}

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
                                                            self.partial = joined[start..].to_vec();
                    String::from_utf8_lossy(&joined[..start]).into_owned()
                } else {
                                        let (text, _, _) = encoding_rs::WINDOWS_1251.decode(&joined);
                    text.into_owned()
                }
            }
        }
    }

            pub fn flush(&mut self) -> Option<String> {
        let partial = std::mem::take(&mut self.partial);
        if partial.is_empty() {
            return None;
        }
        let (text, _, _) = encoding_rs::WINDOWS_1251.decode(&partial);
        Some(text.into_owned())
    }
}
