/// Прямоугольный патч кадра VNC: позиция, размеры и RGBA-пиксели.
///
/// # Contracts
/// - Requires: конструируется вызывающим; `rgba` должен содержать ровно
///   `width * height * 4` байт для ненулевых размеров и может быть любым для
///   нулевых.
/// - Ensures: поля — координаты/размеры в пикселях (`u16`) и RGBA-буфер.
/// - Errors: нарушения проверяются в [`apply_patches`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RectPatch {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
    pub rgba: Vec<u8>,
}

/// Ошибка проверки или применения патчей кадра.
///
/// # Contracts
/// - Requires: нет, формируется [`apply_patches`].
/// - Ensures: вариант кодирует неверный размер буфера, выход за границы
///   (`patch` — индекс в батче), несоответствие длины payload или переполнение
///   арифметики координат.
/// - Errors: не применимо (это тип ошибки).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PatchError {
    InvalidFrameBuffer,
    OutOfBounds { patch: usize, x: u16, y: u16, width: u16, height: u16 },
    BadPayload { patch: usize, expected: usize, actual: usize },
    ArithmeticOverflow,
}

impl std::fmt::Display for PatchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PatchError::InvalidFrameBuffer => write!(f, "размер буфера кадра не равен w*h*4"),
            PatchError::OutOfBounds { patch, x, y, width, height } => {
                write!(f, "патч {patch} ({x},{y},{width}x{height}) выходит за кадр")
            }
            PatchError::BadPayload { patch, expected, actual } => {
                write!(f, "патч {patch}: ожидалось {expected} байт, пришло {actual}")
            }
            PatchError::ArithmeticOverflow => write!(f, "переполнение при расчёте координат"),
        }
    }
}

impl std::error::Error for PatchError {}

fn validate(buf: &[u8], w: u16, h: u16, patches: &[RectPatch]) -> Result<usize, PatchError> {
    let w_usize = w as usize;
    let h_usize = h as usize;
    let expected = w_usize
        .checked_mul(h_usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or(PatchError::ArithmeticOverflow)?;
    if buf.len() != expected {
        return Err(PatchError::InvalidFrameBuffer);
    }
    for (idx, p) in patches.iter().enumerate() {
        let pw = p.width as usize;
        let ph = p.height as usize;
        if pw == 0 || ph == 0 {
            continue;
        }
        let right = (p.x as usize).checked_add(pw).ok_or(PatchError::ArithmeticOverflow)?;
        let bottom = (p.y as usize).checked_add(ph).ok_or(PatchError::ArithmeticOverflow)?;
        if right > w_usize || bottom > h_usize {
            return Err(PatchError::OutOfBounds {
                patch: idx,
                x: p.x,
                y: p.y,
                width: p.width,
                height: p.height,
            });
        }
        let need = pw
            .checked_mul(ph)
            .and_then(|n| n.checked_mul(4))
            .ok_or(PatchError::ArithmeticOverflow)?;
        if p.rgba.len() != need {
            return Err(PatchError::BadPayload { patch: idx, expected: need, actual: p.rgba.len() });
        }
    }
    Ok(expected)
}

/// Применяет батч прямоугольных патчей к RGBA-буферу кадра.
///
/// Требуется точное совпадение `buf.len() == w * h * 4`; все произведения и
/// суммы проверяются на переполнение (`checked_*`). Патчи с `width == 0` или
/// `height == 0` пропускаются целиком независимо от `x`/`y`/`rgba` (ни один
/// пиксель не затрагивается и payload не проверяется). Для остальных патчей
/// проверяются границы (`x + width <= w`, `y + height <= h`) и точная длина
/// `rgba == width * height * 4`. Весь батч валидируется до первой записи,
/// поэтому при `Err` буфер остаётся неизменным (атомарность). При `Ok` патчи
/// применяются в порядке среза, более поздние перекрытия перезаписывают
/// более ранние. Корректность построчного копирования сверяется с наивной
/// по-пиксельной эталонной моделью в тестах.
///
/// # Contracts
/// - Requires: произвольные `buf`, `w`, `h`, `patches`.
/// - Ensures: при `Ok` в буфере записаны все ненулевые патчи в порядке среза;
///   при `Err` `buf` побайтно не изменён.
/// - Errors: `ArithmeticOverflow` при переполнении в расчёте размеров или
///   координат; `InvalidFrameBuffer` при `buf.len() != w * h * 4`;
///   `OutOfBounds { patch, .. }` при выходе патча за кадр; `BadPayload
///   { patch, expected, actual }` при неверной длине `rgba`.
pub fn apply_patches(buf: &mut [u8], w: u16, h: u16, patches: &[RectPatch]) -> Result<(), PatchError> {
    let frame_len = validate(buf, w, h, patches)?;
    if frame_len == 0 {
        return Ok(());
    }
    let w_usize = w as usize;
    let dst_stride = w_usize * 4;
    for (idx, p) in patches.iter().enumerate() {
        let pw = p.width as usize;
        let ph = p.height as usize;
        if pw == 0 || ph == 0 {
            continue;
        }
        let src_stride = pw * 4;
        let row_bytes = pw * 4;
        for row in 0..ph {
            let src_start = row * src_stride;
            let dst_start = (p.y as usize + row) * dst_stride + p.x as usize * 4;
            let dst_end = dst_start + row_bytes;
            let src_end = src_start + row_bytes;
            let dst = buf
                .get_mut(dst_start..dst_end)
                .ok_or(PatchError::ArithmeticOverflow)?;
            let src = p
                .rgba
                .get(src_start..src_end)
                .ok_or(PatchError::BadPayload { patch: idx, expected: src_end, actual: p.rgba.len() })?;
            dst.copy_from_slice(src);
        }
    }
    Ok(())
}

#[cfg(test)]
mod vnc_props;
