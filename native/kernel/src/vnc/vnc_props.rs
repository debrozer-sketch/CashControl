#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::super::{apply_patches, PatchError, RectPatch};

    fn naive_apply(buf: &[u8], w: u16, patches: &[RectPatch]) -> Vec<u8> {
        let mut out = buf.to_vec();
        let w = w as usize;
        for p in patches {
            let pw = p.width as usize;
            let ph = p.height as usize;
            for dy in 0..ph {
                for dx in 0..pw {
                    let si = (dy * pw + dx) * 4;
                    let di = ((p.y as usize + dy) * w + (p.x as usize + dx)) * 4;
                    out[di..di + 4].copy_from_slice(&p.rgba[si..si + 4]);
                }
            }
        }
        out
    }

    fn px(r: u8, g: u8, b: u8, a: u8) -> Vec<u8> {
        vec![r, g, b, a]
    }

    fn valid_batch(w: u16, h: u16, seed: u64, count: usize) -> (Vec<u8>, Vec<RectPatch>) {
        let buf: Vec<u8> = (0..(w as usize * h as usize * 4))
            .map(|i| (i as u8).wrapping_mul(7))
            .collect();
        let mut rng = seed;
        let mut patches = Vec::new();
        for _ in 0..count {
            rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
            let x = (rng % w as u64) as u16;
            rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
            let y = (rng % h as u64) as u16;
            rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
            let width = 1 + (rng % (w - x) as u64) as u16;
            rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
            let height = 1 + (rng % (h - y) as u64) as u16;
            let rgba: Vec<u8> = (0..width as usize * height as usize * 4)
                .map(|i| ((i + seed as usize) % 251) as u8)
                .collect();
            patches.push(RectPatch { x, y, width, height, rgba });
        }
        (buf, patches)
    }

    proptest! {
        #[test]
        fn prop_matches_naive_model(
            w in 1u16..=8,
            h in 1u16..=8,
            seed in any::<u64>(),
            count in 0usize..=4,
        ) {
            let buf: Vec<u8> = (0..(w as usize * h as usize * 4)).map(|i| (i as u8).wrapping_mul(7)).collect();
            let mut rng = seed;
            let mut patches = Vec::new();
            for _ in 0..count {
                rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
                let x = (rng % w as u64) as u16;
                rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
                let y = (rng % h as u64) as u16;
                rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
                let width = 1 + (rng % (w - x) as u64) as u16;
                rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
                let height = 1 + (rng % (h - y) as u64) as u16;
                let rgba: Vec<u8> = (0..width as usize * height as usize * 4).map(|i| ((i + seed as usize) % 251) as u8).collect();
                patches.push(RectPatch { x, y, width, height, rgba });
            }
            let expected = naive_apply(&buf, w, &patches);
            let mut actual = buf.clone();
            apply_patches(&mut actual, w, h, &patches).unwrap();
            prop_assert_eq!(actual, expected);
        }

        #[test]
        fn prop_idempotent(
            w in 1u16..=8,
            h in 1u16..=8,
            seed in any::<u64>(),
            count in 0usize..=4,
        ) {
            let (base, patches) = valid_batch(w, h, seed, count);
            let mut once = base.clone();
            apply_patches(&mut once, w, h, &patches).unwrap();
            let mut twice = once.clone();
            apply_patches(&mut twice, w, h, &patches).unwrap();
            prop_assert_eq!(twice, once);
        }

        #[test]
        fn prop_hostile_inputs_never_panic_and_atomic(
            w in any::<u16>(),
            h in any::<u16>(),
            buf in proptest::collection::vec(any::<u8>(), 0..64),
            raw_patches in proptest::collection::vec(
                (
                    any::<u16>(),
                    any::<u16>(),
                    any::<u16>(),
                    any::<u16>(),
                    proptest::collection::vec(any::<u8>(), 0..32),
                ),
                0..4,
            ),
        ) {
            let patches: Vec<RectPatch> = raw_patches
                .into_iter()
                .map(|(x, y, width, height, rgba)| RectPatch { x, y, width, height, rgba })
                .collect();
            let snapshot = buf.clone();
            let mut actual = buf;
            let result = apply_patches(&mut actual, w, h, &patches);
            match result {
                Ok(()) => {
                    let expected = (w as usize)
                        .checked_mul(h as usize)
                        .and_then(|n| n.checked_mul(4));
                    prop_assert_eq!(expected, Some(actual.len()));
                }
                Err(_) => prop_assert_eq!(actual, snapshot),
            }
        }

        #[test]
        fn prop_invalid_patch_in_valid_frame_keeps_buffer(
            w in 1u16..=6,
            h in 1u16..=6,
            seed in any::<u64>(),
            raw_len in 0u8..=8,
            oob in any::<bool>(),
        ) {
            let (base, mut patches) = valid_batch(w, h, seed, 1);
            let bad = if oob {
                RectPatch {
                    x: 0,
                    y: 0,
                    width: w + 1,
                    height: 1,
                    rgba: vec![0; (w as usize + 1) * 4],
                }
            } else {
                let len = if raw_len >= 4 { raw_len + 1 } else { raw_len } as usize;
                RectPatch { x: 0, y: 0, width: 1, height: 1, rgba: vec![0; len] }
            };
            patches.push(bad);
            let snapshot = base.clone();
            let mut buf = base;
            let result = apply_patches(&mut buf, w, h, &patches);
            prop_assert!(result.is_err());
            prop_assert_eq!(buf, snapshot);
        }
    }

    #[test]
    fn regress_extra_py_bug() {
        let base = vec![0u8; 4 * 4 * 4];
        let rgba: Vec<u8> = (0..2 * 2 * 4).map(|i| (i + 1) as u8).collect();
        let p = RectPatch { x: 1, y: 1, width: 2, height: 2, rgba };
        let expected = naive_apply(&base, 4, &[p.clone()]);
        let mut buf = base;
        apply_patches(&mut buf, 4, 4, &[p]).unwrap();
        assert_eq!(buf, expected);
        assert_eq!(&buf[0..4], &[0, 0, 0, 0]);
        assert_eq!(&buf[(1 * 4 + 1) * 4..(1 * 4 + 2) * 4], &[1, 2, 3, 4]);
    }

    #[test]
    fn regress_invalid_batch_is_atomic() {
        let original = vec![7u8; 4 * 4 * 4];
        let good = RectPatch { x: 0, y: 0, width: 1, height: 1, rgba: px(1, 2, 3, 4) };
        let bad = RectPatch { x: 3, y: 3, width: 2, height: 1, rgba: vec![0; 8] };
        let mut buf = original.clone();
        let err = apply_patches(&mut buf, 4, 4, &[good, bad]).unwrap_err();
        assert!(matches!(err, PatchError::OutOfBounds { patch: 1, .. }));
        assert_eq!(buf, original);
    }

    #[test]
    fn regress_bad_payload_is_error() {
        let mut buf = vec![0u8; 2 * 2 * 4];
        let p = RectPatch { x: 0, y: 0, width: 2, height: 2, rgba: vec![0; 4] };
        assert!(matches!(apply_patches(&mut buf, 2, 2, &[p]), Err(PatchError::BadPayload { .. })));
    }

    #[test]
    fn regress_error_display_texts() {
        assert_eq!(
            PatchError::InvalidFrameBuffer.to_string(),
            "размер буфера кадра не равен w*h*4"
        );
        assert_eq!(
            PatchError::OutOfBounds { patch: 1, x: 2, y: 3, width: 4, height: 5 }.to_string(),
            "патч 1 (2,3,4x5) выходит за кадр"
        );
        assert_eq!(
            PatchError::BadPayload { patch: 2, expected: 8, actual: 4 }.to_string(),
            "патч 2: ожидалось 8 байт, пришло 4"
        );
        assert_eq!(
            PatchError::ArithmeticOverflow.to_string(),
            "переполнение при расчёте координат"
        );
    }

    #[test]
    fn regress_zero_dimension_patch_skipped() {
        let mut buf = vec![0u8; 2 * 2 * 4];
        let width_zero = RectPatch { x: 0, y: 0, width: 0, height: 1, rgba: vec![1] };
        assert_eq!(apply_patches(&mut buf, 2, 2, &[width_zero]), Ok(()));
        let height_zero = RectPatch { x: 0, y: 0, width: 1, height: 0, rgba: vec![1] };
        assert_eq!(apply_patches(&mut buf, 2, 2, &[height_zero]), Ok(()));
        let off_frame = RectPatch { x: 10, y: 0, width: 0, height: 1, rgba: vec![] };
        assert_eq!(apply_patches(&mut buf, 2, 2, &[off_frame]), Ok(()));
        assert_eq!(buf, vec![0u8; 2 * 2 * 4]);
    }

    #[test]
    fn regress_split_patch_metamorphic() {
        let w = 3u16;
        let h = 2u16;
        let base = vec![9u8; w as usize * h as usize * 4];
        let whole = RectPatch {
            x: 1,
            y: 0,
            width: 2,
            height: 2,
            rgba: vec![
                1, 2, 3, 4, 5, 6, 7, 8,
                9, 10, 11, 12, 13, 14, 15, 16,
            ],
        };
        let left = RectPatch { x: 1, y: 0, width: 1, height: 2, rgba: vec![1, 2, 3, 4, 9, 10, 11, 12] };
        let right = RectPatch { x: 2, y: 0, width: 1, height: 2, rgba: vec![5, 6, 7, 8, 13, 14, 15, 16] };
        let mut a = base.clone();
        let mut b = base;
        apply_patches(&mut a, w, h, &[whole]).unwrap();
        apply_patches(&mut b, w, h, &[left, right]).unwrap();
        assert_eq!(a, b);
    }
}
