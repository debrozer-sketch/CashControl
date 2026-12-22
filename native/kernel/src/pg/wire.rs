use super::WireError;

pub fn u8(b: &[u8]) -> Result<u8, WireError> {
    b.first().copied().ok_or(WireError::TooShort { expected: 1, got: b.len() })
}

pub fn u16(b: &[u8]) -> Result<u16, WireError> {
    let a: [u8; 2] = b.try_into().map_err(|_| WireError::TooShort { expected: 2, got: b.len() })?;
    Ok(u16::from_be_bytes(a))
}

pub fn i16(b: &[u8]) -> Result<i16, WireError> {
    let a: [u8; 2] = b.try_into().map_err(|_| WireError::TooShort { expected: 2, got: b.len() })?;
    Ok(i16::from_be_bytes(a))
}

pub fn i32(b: &[u8]) -> Result<i32, WireError> {
    let a: [u8; 4] = b.try_into().map_err(|_| WireError::TooShort { expected: 4, got: b.len() })?;
    Ok(i32::from_be_bytes(a))
}

pub fn i64(b: &[u8]) -> Result<i64, WireError> {
    let a: [u8; 8] = b.try_into().map_err(|_| WireError::TooShort { expected: 8, got: b.len() })?;
    Ok(i64::from_be_bytes(a))
}

pub fn u32(b: &[u8]) -> Result<u32, WireError> {
    let a: [u8; 4] = b.try_into().map_err(|_| WireError::TooShort { expected: 4, got: b.len() })?;
    Ok(u32::from_be_bytes(a))
}

pub fn f32(b: &[u8]) -> Result<f32, WireError> {
    let a: [u8; 4] = b.try_into().map_err(|_| WireError::TooShort { expected: 4, got: b.len() })?;
    Ok(f32::from_be_bytes(a))
}

pub fn f64(b: &[u8]) -> Result<f64, WireError> {
    let a: [u8; 8] = b.try_into().map_err(|_| WireError::TooShort { expected: 8, got: b.len() })?;
    Ok(f64::from_be_bytes(a))
}

pub fn slice(b: &[u8], start: usize, len: usize) -> Result<&[u8], WireError> {
    let end = start.checked_add(len).ok_or(WireError::TooShort { expected: usize::MAX, got: b.len() })?;
    b.get(start..end).ok_or(WireError::TooShort { expected: end, got: b.len() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_big_endian_and_rejects_short() {
        assert_eq!(i32(&[0, 0, 0, 7]).unwrap(), 7);
        assert!(i16(&[1]).is_err());
        assert!(u16(&[0, 5]).unwrap() == 5);
        assert!(slice(&[1, 2, 3], 2, 5).is_err());
        assert!(slice(&[1, 2, 3], usize::MAX, 1).is_err());
    }
}
