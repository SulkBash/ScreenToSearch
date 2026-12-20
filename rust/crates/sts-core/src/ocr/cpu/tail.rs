//! Fused stride-two upsampling pair. Keep the FP32 accumulation order.
use std::arch::x86_64::*;
const WB: &[u8; 9700] = include_bytes!("data/tail.bin");
static W: [f32; 2425] = unsafe { std::mem::transmute(*WB) };
#[inline(always)]
unsafe fn expand(a: [__m256; 4], dst: *mut f32) {
    unsafe {
        let u = _mm256_unpacklo_ps(a[0], a[1]);
        let v = _mm256_unpackhi_ps(a[0], a[1]);
        let s = _mm256_unpacklo_ps(a[2], a[3]);
        let t = _mm256_unpackhi_ps(a[2], a[3]);
        let lo = _mm256_shuffle_ps::<68>(u, s);
        let hi = _mm256_shuffle_ps::<238>(u, s);
        let l2 = _mm256_shuffle_ps::<68>(v, t);
        let h2 = _mm256_shuffle_ps::<238>(v, t);
        _mm256_storeu_ps(dst, _mm256_permute2f128_ps::<32>(lo, hi));
        _mm256_storeu_ps(dst.add(8), _mm256_permute2f128_ps::<32>(l2, h2));
        _mm256_storeu_ps(dst.add(16), _mm256_permute2f128_ps::<49>(lo, hi));
        _mm256_storeu_ps(dst.add(24), _mm256_permute2f128_ps::<49>(l2, h2));
    }
}
#[target_feature(enable = "avx2,fma")]
unsafe fn stripe(src: &[f32], dst: &mut [f32], width: usize, y: usize) {
    unsafe {
        let hw = src.len() / 24;
        let zero = _mm256_setzero_ps();
        for row in 0..dst.len() / (width * 16) {
            for x in (0..width).step_by(8) {
                let mut tile = [[zero; 4]; 24];
                let mut input = [zero; 24];
                for k in 0..24 {
                    input[k] = _mm256_loadu_ps(src.as_ptr().add((y + row) * width + x + k * hw));
                }
                for ch in (0..24).step_by(2) {
                    let mut f = [zero; 8];
                    for k in 0..24 {
                        for j in 0..8 {
                            f[j] = _mm256_fmadd_ps(
                                input[k],
                                _mm256_set1_ps(W[k * 96 + ch * 4 + j]),
                                f[j],
                            );
                        }
                    }
                    for j in 0..8 {
                        tile[ch + j / 4][j % 4] = _mm256_max_ps(
                            _mm256_add_ps(f[j], _mm256_set1_ps(W[2304 + ch + j / 4])),
                            zero,
                        );
                    }
                }
                for side in 0..2 {
                    let mut b = [zero; 8];
                    for k in 0..24 {
                        for j in 0..4 {
                            let v = _mm256_set1_ps(W[2328 + k * 4 + j]);
                            b[j] = _mm256_fmadd_ps(tile[k][side * 2], v, b[j]);
                            b[4 + j] = _mm256_fmadd_ps(tile[k][side * 2 + 1], v, b[4 + j]);
                        }
                    }
                    for j in 0..8 {
                        b[j] = _mm256_add_ps(b[j], _mm256_set1_ps(W[2424]));
                    }
                    for i in 0..2 {
                        expand(
                            [b[i * 2], b[i * 2 + 1], b[i * 2 + 4], b[i * 2 + 5]],
                            dst.as_mut_ptr()
                                .add((row * 4 + side * 2 + i) * 4 * width + x * 4),
                        );
                    }
                }
            }
        }
    }
}

pub(super) fn run(src: &[f32], dst: &mut [f32], width: usize) {
    use rayon::prelude::*;
    assert!(
        width > 0
            && width % 8 == 0
            && src.len() % (width * 24) == 0
            && dst.len() == src.len() / 24 * 16
    );
    assert!(is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma"));
    // Each disjoint group contains at most four source rows. The packed
    // transposed convolutions expand each input lane to a 4x4 output patch.
    dst.par_chunks_mut(width * 16 * 4)
        .enumerate()
        .for_each(|(i, chunk)| unsafe { stripe(src, chunk, width, i * 4) });
}
