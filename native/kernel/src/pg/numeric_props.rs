use proptest::prelude::*;

use super::numeric::{decode_numeric, NumericError, Sign};
use super::numeric_model::{valid_canonical, ModelNumeric};

fn legacy_decode_numeric(b: &[u8]) -> String {
    if b.len() < 8 {
        return String::new();
    }
    let nd = i16::from_be_bytes([b[0], b[1]]) as i32;
    let weight = i16::from_be_bytes([b[2], b[3]]) as i32;
    let sign = u16::from_be_bytes([b[4], b[5]]);
    let dscale = i16::from_be_bytes([b[6], b[7]]).max(0) as usize;
    match sign {
        0xC000 => return "NaN".into(),
        0xD000 => return "Infinity".into(),
        0xF000 => return "-Infinity".into(),
        _ => {}
    }
    let digit = |i: i32| -> u16 {
        if i >= 0 && i < nd {
            let o = 8 + (i as usize) * 2;
            u16::from_be_bytes([b[o], b[o + 1]])
        } else {
            0
        }
    };
    let mut s = String::new();
    if sign == 0x4000 {
        s.push('-');
    }
    if weight < 0 {
        s.push('0');
    } else {
        for i in 0..=weight {
            if i == 0 {
                s.push_str(&digit(i).to_string());
            } else {
                s.push_str(&format!("{:04}", digit(i)));
            }
        }
    }
    if dscale > 0 {
        s.push('.');
        let mut frac = String::new();
        let mut i = weight + 1;
        while frac.len() < dscale {
            frac.push_str(&format!("{:04}", digit(i)));
            i += 1;
        }
        s.push_str(&frac[..dscale]);
    }
    s
}

proptest! {
    #[test]
    fn prop_never_panics_on_arbitrary_bytes(bytes in proptest::collection::vec(any::<u8>(), 0..80)) {
        let _ = decode_numeric(&bytes);
    }

    #[test]
    fn prop_matches_model_and_legacy(
        weight in -3i16..=4,
        dscale in 0u16..=10,
        sign in prop_oneof![Just(Sign::Pos), Just(Sign::Neg)],
        nd in 0usize..=5,
        first in 1u16..=9999,
        rest in proptest::collection::vec(0u16..=9999, 0..=4),
    ) {
        let mut digits = Vec::new();
        if nd > 0 {
            digits.push(first);
            for i in 0..(nd - 1).min(rest.len()) {
                digits.push(rest[i]);
            }
        }
        let m = ModelNumeric { sign, weight, dscale, digits };
        let bytes = m.encode();
        let got = decode_numeric(&bytes).expect("model numeric must decode");
        let expected = m.format_model().expect("model must format");
        prop_assert_eq!(&got, &expected);
        if valid_canonical(&m) {
            prop_assert_eq!(&got, &legacy_decode_numeric(&bytes));
        }
        prop_assert!(!got.starts_with("-0") || got.starts_with("-0."));
        if dscale == 0 {
            prop_assert!(!got.contains('.'));
        } else {
            let frac_len = got.rsplit('.').next().map(|x| x.len()).unwrap_or(0);
            prop_assert_eq!(frac_len, dscale as usize);
        }
    }
}

#[test]
fn regress_short_buffer_with_nd_is_error() {
    let mut b = vec![0u8; 8];
    b[0..2].copy_from_slice(&1i16.to_be_bytes());
    assert_eq!(decode_numeric(&b), Err(NumericError::InvalidLength));
}

#[test]
fn regress_digit_out_of_range_is_error() {
    let mut b = Vec::new();
    b.extend(1i16.to_be_bytes());
    b.extend(0i16.to_be_bytes());
    b.extend(0x0000u16.to_be_bytes());
    b.extend(0i16.to_be_bytes());
    b.extend(10_000u16.to_be_bytes());
    assert_eq!(
        decode_numeric(&b),
        Err(NumericError::InvalidDigit { index: 0, value: 10_000 })
    );
}

#[test]
fn regress_zero_with_weight_is_zero() {
    let m = ModelNumeric { sign: Sign::Pos, weight: 3, dscale: 2, digits: vec![] };
    assert_eq!(decode_numeric(&m.encode()).unwrap(), "0.00");
}

#[test]
fn regress_negative_zero_has_no_minus() {
    let m = ModelNumeric { sign: Sign::Neg, weight: 0, dscale: 2, digits: vec![0] };
    assert_eq!(decode_numeric(&m.encode()).unwrap(), "0.00");
}

#[test]
fn regress_huge_weight_is_rejected() {
    let mut b = Vec::new();
    b.extend(1i16.to_be_bytes());
    b.extend(i16::MAX.to_be_bytes());
    b.extend(0x0000u16.to_be_bytes());
    b.extend(0i16.to_be_bytes());
    b.extend(1u16.to_be_bytes());
    assert!(matches!(decode_numeric(&b), Err(NumericError::OutputTooLarge { .. })));
}

#[test]
fn regress_trailing_bytes_rejected() {
    let m = ModelNumeric { sign: Sign::Pos, weight: 0, dscale: 0, digits: vec![7] };
    let mut b = m.encode();
    b.push(0);
    assert_eq!(decode_numeric(&b), Err(NumericError::InvalidLength));
}

#[test]
fn regress_hidden_digits_do_not_leak_sign() {
    let neg_scale0 = ModelNumeric { sign: Sign::Neg, weight: -1, dscale: 0, digits: vec![1] };
    let pos_scale0 = ModelNumeric { sign: Sign::Pos, weight: -1, dscale: 0, digits: vec![1] };
    assert_eq!(decode_numeric(&neg_scale0.encode()).unwrap(), "0");
    assert_eq!(decode_numeric(&pos_scale0.encode()).unwrap(), "0");

    let neg_scale2 = ModelNumeric { sign: Sign::Neg, weight: -1, dscale: 2, digits: vec![1] };
    let pos_scale2 = ModelNumeric { sign: Sign::Pos, weight: -1, dscale: 2, digits: vec![1] };
    assert_eq!(decode_numeric(&neg_scale2.encode()).unwrap(), "0.00");
    assert_eq!(decode_numeric(&pos_scale2.encode()).unwrap(), "0.00");
}

#[test]
fn regress_special_sign_codes_format() {
    for (raw, expected) in [(0xC000u16, "NaN"), (0xD000, "Infinity"), (0xF000, "-Infinity")] {
        let mut b = Vec::new();
        b.extend(0i16.to_be_bytes());
        b.extend(0i16.to_be_bytes());
        b.extend(raw.to_be_bytes());
        b.extend(0i16.to_be_bytes());
        assert_eq!(decode_numeric(&b).unwrap(), expected);
    }
}
