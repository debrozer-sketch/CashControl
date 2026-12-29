use proptest::prelude::*;

use super::numeric::{decode_numeric, NumericError, NumericView, Sign, MAX_OUTPUT_BYTES};
use super::numeric_model::{valid_canonical, ModelNumeric};

fn wire_numeric(nd: i16, weight: i16, sign: u16, dscale: i16, digits: &[u16]) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend(nd.to_be_bytes());
    b.extend(weight.to_be_bytes());
    b.extend(sign.to_be_bytes());
    b.extend(dscale.to_be_bytes());
    for d in digits {
        b.extend(d.to_be_bytes());
    }
    b
}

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

fn append_four_zeros(unsigned: &str) -> String {
    let mut s = String::with_capacity(unsigned.len() + 4);
    s.push_str(unsigned);
    s.push_str("0000");
    let trimmed = s.trim_start_matches('0');
    if trimmed.is_empty() {
        "0".to_string()
    } else {
        trimmed.to_string()
    }
}

proptest! {
    #[test]
    fn prop_never_panics_on_arbitrary_bytes(bytes in proptest::collection::vec(any::<u8>(), 0..80)) {
        let _ = decode_numeric(&bytes);
    }

    #[test]
    fn prop_metamorphic_sign_flip(
        weight in 0i16..=2,
        dscale in 0u16..=4,
        first in 1u16..=9999,
        rest in proptest::collection::vec(0u16..=9999, 0..=2),
    ) {
        let max_groups = weight as usize + 1;
        let mut digits = vec![first];
        let extra = rest.len().min(max_groups.saturating_sub(1));
        for &d in rest.iter().take(extra) {
            digits.push(d);
        }
        let pos = ModelNumeric { sign: Sign::Pos, weight, dscale, digits: digits.clone() };
        let neg = ModelNumeric { sign: Sign::Neg, weight, dscale, digits };
        prop_assert!(valid_canonical(&pos));
        prop_assert!(valid_canonical(&neg));
        let pos_s = decode_numeric(&pos.encode()).expect("pos must decode");
        let neg_s = decode_numeric(&neg.encode()).expect("neg must decode");
        prop_assert!(!pos_s.starts_with('-'));
        prop_assert!(!pos_s.chars().all(|c| c == '0' || c == '.'));
        prop_assert_eq!(&neg_s, &format!("-{pos_s}"));
        prop_assert_eq!(neg_s.trim_start_matches('-'), pos_s.as_str());
    }

    #[test]
    fn prop_metamorphic_weight_shift(
        weight in -2i16..=2,
        sign in prop_oneof![Just(Sign::Pos), Just(Sign::Neg)],
        first in 1u16..=9999,
        rest in proptest::collection::vec(0u16..=9999, 0..=2),
    ) {
        let max_extra = weight.max(0) as usize;
        let mut digits = vec![first];
        for &d in rest.iter().take(max_extra.min(2)) {
            digits.push(d);
        }
        let m = ModelNumeric { sign, weight, dscale: 0, digits };
        prop_assume!(valid_canonical(&m));
        let shifted = ModelNumeric {
            sign: m.sign,
            weight: m.weight + 1,
            dscale: 0,
            digits: m.digits.clone(),
        };
        prop_assert!(valid_canonical(&shifted));
        let base = decode_numeric(&m.encode()).expect("base must decode");
        let got = decode_numeric(&shifted.encode()).expect("shifted must decode");
        let negative = base.starts_with('-');
        let unsigned = base.trim_start_matches('-');
        let multiplied = append_four_zeros(unsigned);
        let expected = if negative {
            format!("-{multiplied}")
        } else {
            multiplied
        };
        prop_assert_eq!(got, expected);
    }

    #[test]
    fn prop_metamorphic_dscale_zeros(
        d in 1u16..=9999,
        k in 1u16..=4,
        sign in prop_oneof![Just(Sign::Pos), Just(Sign::Neg)],
    ) {
        let m = ModelNumeric { sign, weight: 0, dscale: k, digits: vec![d] };
        prop_assert!(valid_canonical(&m));
        let got = decode_numeric(&m.encode()).expect("must decode");
        let base = d.to_string();
        let suffix = "0".repeat(k as usize);
        let expected = if sign == Sign::Neg {
            format!("-{base}.{suffix}")
        } else {
            format!("{base}.{suffix}")
        };
        prop_assert_eq!(got, expected);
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

#[test]
fn regress_digit_upper_boundary_is_accepted() {
    assert_eq!(
        decode_numeric(&wire_numeric(1, 0, 0x0000, 0, &[9999])).unwrap(),
        "9999"
    );
    assert_eq!(
        decode_numeric(&wire_numeric(1, 0, 0x0000, 0, &[10_000])),
        Err(NumericError::InvalidDigit { index: 0, value: 10_000 })
    );
}

#[test]
fn regress_output_size_boundary() {
    let max = wire_numeric(0, 16382, 0x0000, 2, &[]);
    let view = NumericView::parse(&max).unwrap();
    assert_eq!(view.format().unwrap(), "0.00");
    let mut body = String::new();
    assert_eq!(view.write_body(&mut body), Ok(false));

    let over = wire_numeric(0, 16382, 0x0000, 3, &[]);
    let view = NumericView::parse(&over).unwrap();
    assert_eq!(
        view.format(),
        Err(NumericError::OutputTooLarge { estimated: MAX_OUTPUT_BYTES + 1 })
    );
    let mut body = String::new();
    assert_eq!(
        view.write_body(&mut body),
        Err(NumericError::OutputTooLarge { estimated: MAX_OUTPUT_BYTES + 1 })
    );

    let over_groups = wire_numeric(0, 16382, 0x0000, 3, &[]);
    assert!(decode_numeric(&over_groups).is_err());
}

#[test]
fn regress_noncanonical_zero_trailing_group_has_no_minus() {
    let b = wire_numeric(2, 1, 0x4000, 0, &[0, 0]);
    assert_eq!(decode_numeric(&b).unwrap(), "00000");
}

#[test]
fn regress_model_formats_special_signs() {
    for (sign, expected) in [
        (Sign::NaN, "NaN"),
        (Sign::Infinity, "Infinity"),
        (Sign::NegInfinity, "-Infinity"),
    ] {
        let m = ModelNumeric { sign, weight: 0, dscale: 0, digits: Vec::new() };
        assert_eq!(m.format_model().unwrap(), expected);
        assert_eq!(decode_numeric(&m.encode()).unwrap(), expected);
    }
}

#[test]
fn regress_model_output_size_boundary() {
    let ok = ModelNumeric { sign: Sign::Pos, weight: 16382, dscale: 6, digits: vec![1] };
    let s = ok.format_model().unwrap();
    assert_eq!(s.len(), MAX_OUTPUT_BYTES);
    let too_big = ModelNumeric { sign: Sign::Pos, weight: 16382, dscale: 7, digits: vec![1] };
    assert_eq!(too_big.format_model(), Err("too large"));
}

#[test]
fn regress_model_valid_canonical_edges() {
    let pos = |weight, dscale, digits| ModelNumeric {
        sign: Sign::Pos,
        weight,
        dscale,
        digits,
    };
    assert!(!valid_canonical(&pos(0, 32768, vec![1])));
    assert!(valid_canonical(&pos(0, 32767, vec![1])));
    assert!(!valid_canonical(&pos(0, 32769, vec![1])));
    assert!(!valid_canonical(&pos(0, 0, vec![0])));
    assert!(valid_canonical(&pos(0, 0, vec![9999])));
    assert!(!valid_canonical(&pos(0, 4, vec![1, 10001])));
    assert!(!valid_canonical(&pos(0, 0, vec![1, 1])));
    assert!(valid_canonical(&pos(-2, 5, vec![1000])));
    assert!(!valid_canonical(&pos(-2, 3, vec![10])));
    assert!(valid_canonical(&pos(0, 0, vec![])));
    assert!(!valid_canonical(&pos(1, 0, vec![])));
    assert!(!valid_canonical(&ModelNumeric {
        sign: Sign::Neg,
        weight: 0,
        dscale: 0,
        digits: Vec::new(),
    }));

    let mut max_ok = vec![0u16; 32767];
    max_ok[0] = 1;
    assert!(valid_canonical(&pos(0, 0, max_ok)));
    let mut too_long = vec![0u16; 32768];
    too_long[0] = 1;
    assert!(!valid_canonical(&pos(0, 0, too_long)));
    let mut longer = vec![0u16; 32769];
    longer[0] = 1;
    assert!(!valid_canonical(&pos(0, 0, longer)));
}
