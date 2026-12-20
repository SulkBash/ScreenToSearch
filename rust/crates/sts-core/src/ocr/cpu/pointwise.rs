//! Exact run compression in 48-channel blocked layout (six planes of eight).
//! Sampling only determines whether to try compression. Before a position
//! can be removed every lane must match, including the sign bit of zero.
//! Phase 0 is position-independent. Phase 1 reads a 3x3 neighborhood, so
//! compare entire columns including halo rows and keep both edges and one
//! interior representative. Restore every position before the next stage.
use ort::{session::Session, value::TensorRef};
use rayon::prelude::*;
#[inline(always)]
fn same(src: &[f32], idx: usize) -> bool {
    // Bits include the sign bit on zero.
    assert!(idx >= 8 && idx + 8 <= src.len());
    unsafe {
        let p = src.as_ptr().add(idx);
        p.cast::<[u32; 8]>().read_unaligned() == p.sub(8).cast::<[u32; 8]>().read_unaligned()
    }
}
struct Pack {
    pick: Vec<usize>,
    map: Vec<usize>,
}
impl Pack {
    fn new(n: usize) -> Self {
        Self {
            pick: Vec::with_capacity(n),
            map: vec![0; n],
        }
    }
    fn choose(&mut self, data: &[f32], rows: usize, w: usize, phase: usize) -> usize {
        let plane = rows * w;
        let len = if phase == 0 { plane } else { w };
        if len < 16 {
            return len;
        }
        let match_at = |x: usize, probe: bool| {
            let base = if phase == 0 { x } else { w + x };
            if !same(data, base * 8) || !same(data, (5 * plane + base) * 8) {
                return false;
            }
            if probe {
                return true;
            }
            if phase == 0 {
                (1..5).all(|g| same(data, (g * plane + x) * 8))
            } else {
                (0..6).all(|g| (0..rows).all(|r| same(data, (g * plane + r * w + x) * 8)))
            }
        };
        let sample = (1..len).step_by(17);
        if sample.clone().filter(|&x| match_at(x, true)).count() * 100 < sample.count() * 20 {
            return len;
        }
        self.pick.clear();
        let mut start = 0;
        for x in 1..=len {
            if x < len && match_at(x, false) {
                continue;
            }
            let n = x - start;
            let base = self.pick.len();
            let keep = n.min(if phase == 0 { 1 } else { 3 });
            self.pick.extend(start..start + keep);
            self.map[start..x].fill(base + usize::from(keep > 1));
            self.map[start] = base;
            self.map[x - 1] = base + keep - 1;
            start = x;
        }
        if self.pick.len() * 100 > len * 95 {
            len
        } else {
            self.pick.len()
        }
    }
}

pub(super) fn run(
    workers: &mut [(Session, Session)],
    src: &[f32],
    dst: &mut [f32],
    h: usize,
    w: usize,
    phase: usize,
) -> Result<(), String> {
    let num = workers.len().min(h);
    let chunk = h.div_ceil(num);
    let mut bands: Vec<Vec<&mut [f32]>> = (0..num).map(|_| vec![]).collect();
    for plane in dst.chunks_exact_mut(8 * h * w) {
        for (s, row) in bands.iter_mut().zip(plane.chunks_mut(8 * chunk * w)) {
            s.push(row);
        }
    }
    bands
        .into_par_iter()
        .zip(workers.par_iter_mut())
        .enumerate()
        .try_for_each(|(i, (mut slices, worker))| -> Result<(), String> {
            let base = i * chunk;
            if base >= h {
                return Ok(());
            }
            let model = if phase == 0 {
                &mut worker.0
            } else {
                &mut worker.1
            };
            let stop = h.min(base + chunk);
            let block = 512usize.div_ceil(w).max(1);
            let mut buf = vec![0f32; (block + 2 * phase) * w * 48];

            let mut p = Pack::new(block * w);

            for y in (base..stop).step_by(block) {
                let nr = block.min(stop - y);
                let padded = nr + 2 * phase;
                let top = y.saturating_sub(phase);
                let bottom = (y + nr + phase).min(h);
                let offset = top + phase - y;
                for g in 0..6 {
                    let data = &mut buf[g * padded * w * 8..(g + 1) * padded * w * 8];
                    if bottom - top < padded {
                        data.fill(0.);
                    }
                    data[offset * w * 8..(offset + bottom - top) * w * 8]
                        .copy_from_slice(&src[(g * h + top) * w * 8..(g * h + bottom) * w * 8]);
                }
                let orig = if phase == 0 { nr * w } else { w };
                let n = p.choose(&buf[..padded * w * 48], padded, w, phase);
                let (hh, ww) = if n == orig {
                    (padded, w)
                } else {
                    for line in 0..(if phase == 0 { 6 } else { 6 * padded }) {
                        for (k, &src) in p.pick.iter().enumerate() {
                            let from = (line * orig + src) * 8;
                            buf.copy_within(from..from + 8, (line * n + k) * 8);
                        }
                    }

                    (if phase == 0 { 1 } else { padded }, n)
                };
                let input =
                    TensorRef::from_array_view(([1usize, 48, hh, ww], &buf[..hh * ww * 48]))
                        .map_err(|e| e.to_string())?;
                let z = model.run(ort::inputs![input]).map_err(|e| e.to_string())?;
                let (_, v) = z[0]
                    .try_extract_tensor::<f32>()
                    .map_err(|e| e.to_string())?;
                let stride = n * (nr * w / orig) * 8;
                if v.len() != stride * 6 {
                    return Err("Unexpected detector block length".into());
                }
                for (plane, line) in slices.iter_mut().zip(v.chunks_exact(stride)) {
                    let dest = &mut plane[(y - base) * 8 * w..(y - base + nr) * 8 * w];
                    if n == orig {
                        dest.copy_from_slice(line);
                    } else {
                        for (d, l) in dest
                            .chunks_exact_mut(orig * 8)
                            .zip(line.chunks_exact(n * 8))
                        {
                            for (j, u) in d.chunks_exact_mut(8).enumerate() {
                                let i = p.map[j] * 8;
                                u.copy_from_slice(&l[i..i + 8]);
                            }
                        }
                    }
                }
            }

            Ok(())
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_lane_and_both_halos_must_match() {
        let width = 48;
        for rows in [1, 3, 5] {
            let phase = usize::from(rows > 1);
            let mut p = Pack::new(width);
            for group in 0..6 {
                for y in 0..rows {
                    let mut data = vec![0f32; 48 * width * rows];
                    let k = (group * rows + y) * width;
                    data[(k + 20) * 8 + 3] = -0.0;
                    data[(k + 29) * 8 + 6] = f32::from_bits(1);
                    let count = p.choose(&data, rows, width, phase);
                    assert!(count < width);
                    for x in 0..width {
                        for shift in 0..=phase * 2 {
                            let orig = (x + shift).checked_sub(phase).filter(|&i| i < width);
                            let packed =
                                (p.map[x] + shift).checked_sub(phase).filter(|&i| i < count);
                            assert_eq!(orig.is_some(), packed.is_some());
                            if let (Some(i), Some(j)) = (orig, packed) {
                                for lane in 0..8 {
                                    assert_eq!(
                                        data[(k + i) * 8 + lane].to_bits(),
                                        data[(k + p.pick[j]) * 8 + lane].to_bits()
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
