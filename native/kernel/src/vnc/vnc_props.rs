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

    proptest! {
        #[test]
        fn prop_matches_naive_model(
            w in 1u16..=8,
            h in 1u16..=8,
            seed in any::<u64>(),
            count in 0usize..=4,
        ) {
            let mut buf: Vec<u8> = (0..(w as usize * h as usize * 4)).map(|i| (i as u8).wrapping_mul(7)).collect();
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
