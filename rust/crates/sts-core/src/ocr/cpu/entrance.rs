//! Four fused detector convolutions, interleaved with a 2x2 max pool.
//! Safety invariant: stem verifies AVX2/FMA and exact slice lengths. A width
//! divisible by 32 leaves no partial groups of four outputs at either stride.
//! Each Rayon band owns its output rows and private zero-padded line buffers.
//! b0 and b1 hold two rows each. b2 holds four rows across both branches.
//! Every convolution reads K rows per group, each padded to cover the last
//! tile, and emits O planes of eight lanes with disjoint writes. All pointer
//! functions are private and called only under these conditions.
use rayon::prelude::*;
use std::arch::x86_64::*;
static W0: [f32; 672] = unsafe { std::mem::transmute(*include_bytes!("data/w0.bin")) };
static W1: [f32; 1552] = unsafe { std::mem::transmute(*include_bytes!("data/w4.bin")) };
static W2: [f32; 1560] = unsafe { std::mem::transmute(*include_bytes!("data/w8.bin")) };
static W3: [f32; 10392] = unsafe { std::mem::transmute(*include_bytes!("data/w19.bin")) };

#[inline(always)]
unsafe fn conv<
    const GROUPS: usize,
    const K: usize,
    const IC: usize,
    const O: usize,
    const STEP: usize,
    const P: usize,
    const REUSE: bool,
>(
    a: &[*const f32],
    w: &[f32],
    n: usize,
    dst: &[*mut f32],
) {
    unsafe {
        let zero = _mm256_setzero_ps();
        let bias = w.as_ptr().add(GROUPS * K * K * IC * O * 8);
        for x in (0..n).step_by(P) {
            // Four adjacent outputs span nine inputs for stride 2, or five for
            // stride 1. Check every contributing row and channel, including padding.
            // The previous tile is complete and never overlaps the destination.
            if REUSE
                && x >= P
                && (0..GROUPS * K).all(|j| {
                    let p = (*a.get_unchecked(j)).add(x * STEP * IC);
                    equal(p, p.sub(P * STEP * IC), ((P - 1) * STEP + K) * IC)
                })
            {
                for &out in &dst[..O] {
                    std::ptr::copy_nonoverlapping(out.add((x - P) * 8), out.add(x * 8), P * 8);
                }
                continue;
            }
            let mut sum = [[zero; O]; P];
            for g in 0..GROUPS {
                let mut part = [[zero; O]; P];
                for ky in 0..K {
                    let v = *a.get_unchecked(g * K + ky);
                    let filter = w.as_ptr().add((g * K + ky) * K * IC * O * 8);
                    for ix in 0..(K * IC) {
                        let mut ww = [zero; O];
                        for j in 0..O {
                            ww[j] = _mm256_loadu_ps(filter.add((ix * O + j) * 8));
                        }
                        for p in 0..P {
                            let z = _mm256_set1_ps(*v.add((x + p) * STEP * IC + ix));
                            for j in 0..O {
                                part[p][j] = _mm256_fmadd_ps(z, ww[j], part[p][j]);
                            }
                        }
                    }
                }
                for p in 0..P {
                    for j in 0..O {
                        sum[p][j] = _mm256_add_ps(sum[p][j], part[p][j]);
                    }
                }
            }
            for j in 0..O {
                let b = _mm256_loadu_ps(bias.add(j * 8));
                let out = *dst.get_unchecked(j);
                for p in 0..P {
                    _mm256_storeu_ps(
                        out.add((x + p) * 8),
                        _mm256_max_ps(_mm256_add_ps(sum[p][j], b), zero),
                    );
                }
            }
        }
    }
}
#[target_feature(enable = "avx2,fma")]
unsafe fn band<const REUSE: bool>(
    data: &[f32],
    h: usize,
    w: usize,
    start: usize,
    output: (&mut [f32], &mut [f32], &mut [f32]),
) {
    unsafe {
        let n = w / 2;
        let a = h / 2;
        let u = (n + 1) * 8;
        let len = output.0.len() / (n * 4);
        let mut top = vec![0f32; 9 * (w + 1)];
        let mut tmp = vec![0f32; u * 34];
        let b0 = tmp.as_mut_ptr();
        let b1 = b0.add(6 * u);
        let b2 = b1.add(4 * u);
        let out = [
            output.0.as_mut_ptr(),
            output.1.as_mut_ptr(),
            output.2.as_mut_ptr(),
        ];
        let mut b = [std::ptr::null(); 18];
        let mut o = [std::ptr::null_mut(); 3];
        let first = (2 * start).saturating_sub(1);
        for t in first..(2 * (start + len) + 2) {
            for j in 0..3 {
                o[j] = b0.add((t % 2 * 3 + j) * u);
            }
            if t < a {
                for g in 0..3 {
                    for ky in 0..3 {
                        let y = (2 * t + ky).wrapping_sub(1);
                        let i = (g * 3 + ky) * (w + 1);
                        let row = &mut top[i..i + w + 1];
                        if y < h {
                            row[1..].copy_from_slice(&data[(g * h + y) * w..(g * h + y + 1) * w]);
                        }
                        b[g * 3 + ky] = row.as_ptr();
                    }
                }
                conv::<3, 3, 1, 3, 2, 4, REUSE>(&b, &W0, n, &o);
            } else {
                std::ptr::write_bytes(o[0], 0, 3 * u);
            }
            if t <= first {
                continue;
            }
            let r = t - 1;
            for j in 0..2 {
                o[j] = b1.add((r % 2 * 2 + j) * u);
            }
            if r < a {
                for g in 0..3 {
                    let p0 = b0.add((r % 2 * 3 + g) * u);
                    let p1 = b0.add((t % 2 * 3 + g) * u);
                    b[2 * g] = p0;
                    b[2 * g + 1] = p1;
                    let dst = b2.add((r % 4 * 6 + g) * u + 8);
                    let mut prev = _mm256_max_ps(_mm256_loadu_ps(p0), _mm256_loadu_ps(p1));
                    for x in 0..n {
                        let next = _mm256_max_ps(
                            _mm256_loadu_ps(p0.add(8 * x + 8)),
                            _mm256_loadu_ps(p1.add(8 * x + 8)),
                        );
                        _mm256_storeu_ps(dst.add(8 * x), _mm256_max_ps(prev, next));
                        prev = next;
                    }
                }
                conv::<3, 2, 8, 2, 1, 4, REUSE>(&b, &W1, n, &o);
            } else {
                std::ptr::write_bytes(o[0], 0, 2 * u);
            }
            if t < first + 2 {
                continue;
            }
            let y = t - 2;
            for j in 0..3 {
                o[j] = b2.add((y % 4 * 6 + 3 + j) * u + 8);
            }
            for g in 0..2 {
                for k in 0..2 {
                    b[g * 2 + k] = b1.add(((y + k) % 2 * 2 + g) * u);
                }
            }
            conv::<2, 2, 8, 3, 1, 4, REUSE>(&b, &W2, n, &o);
            if y % 2 == 1 && y / 2 >= start {
                for g in 0..6 {
                    for k in 0..3 {
                        b[g * 3 + k] = b2.add((((y + 2 + k) % 4) * 6 + g) * u);
                    }
                }
                for j in 0..3 {
                    o[j] = out[j].add((y / 2 - start) * n * 4);
                }
                conv::<6, 3, 8, 3, 2, 4, REUSE>(&b, &W3, n / 2, &o);
            }
        }
    }
}
pub(super) fn stem<const REUSE: bool>(
    data: &[f32],
    h: usize,
    w: usize,
    output: &mut [f32],
    rows: usize,
) {
    assert!(
        rows > 0
            && h > 0
            && w > 0
            && w % 32 == 0
            && h % 32 == 0
            && h <= 8192
            && w <= 8192
            && data.len() == 3 * h * w
            && output.len() == 24 * h * w / 16
            && is_x86_feature_detected!("avx2")
            && is_x86_feature_detected!("fma")
    );
    let layer = h * w / 2;
    let span = rows * w * 2;
    let (a, b) = output.split_at_mut(layer);
    let (b, c) = b.split_at_mut(layer);
    a.par_chunks_mut(span)
        .zip(b.par_chunks_mut(span))
        .zip(c.par_chunks_mut(span))
        .enumerate()
        .for_each(|(i, ((d, e), f))| unsafe { band::<REUSE>(data, h, w, i * rows, (d, e, f)) });
}

#[inline(always)]
unsafe fn equal(p: *const f32, q: *const f32, len: usize) -> bool {
    unsafe {
        let mut offset = 0;
        while offset + 8 <= len {
            let u = _mm256_loadu_si256(p.add(offset).cast());
            let v = _mm256_loadu_si256(q.add(offset).cast());
            let x = _mm256_xor_si256(u, v);
            if _mm256_testz_si256(x, x) == 0 {
                return false;
            }
            offset += 8;
        }
        (offset..len).all(|i| (*p.add(i)).to_bits() == (*q.add(i)).to_bits())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn skipped_tiles_match_dense_across_worker_boundaries() {
        if !is_x86_feature_detected!("avx2") || !is_x86_feature_detected!("fma") {
            return;
        }
        for (height, width, rows) in [(32, 32, 1), (64, 96, 3), (96, 160, 7), (32, 512, 24)] {
            let mut src = vec![0.25f32; 3 * height * width];
            for (i, v) in src.iter_mut().enumerate() {
                if i % 137 == 0 {
                    *v = -0.5;
                }
                if i % 317 == 0 {
                    *v = f32::from_bits(v.to_bits() ^ 1);
                }
            }
            let mut reference = vec![0.; height * width * 3 / 2];
            let mut copy = reference.clone();
            stem::<false>(&src, height, width, &mut reference, rows);
            stem::<true>(&src, height, width, &mut copy, rows);
            assert!(
                reference
                    .iter()
                    .zip(&copy)
                    .all(|(a, b)| a.to_bits() == b.to_bits())
            );
        }
    }
}
