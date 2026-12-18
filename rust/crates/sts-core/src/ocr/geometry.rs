use crate::models::PointI;

#[derive(Debug, Clone, Copy, Default)]
pub struct PointF {
    pub x: f32,
    pub y: f32,
}

impl PointF {
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
}

/// Exact 3x3 binary box dilation (radius 1) via two separable 1D passes.
pub fn dilate_binary_3x3(src: &[u8], rows: usize, cols: usize) -> Vec<u8> {
    let len = rows * cols;
    let mut tmp = vec![0u8; len];
    let mut dst = vec![0u8; len];
    if rows == 0 || cols == 0 {
        return dst;
    }

    for y in 0..rows {
        let row = y * cols;
        if cols == 1 {
            tmp[row] = src[row];
            continue;
        }
        tmp[row] = src[row] | src[row + 1];
        for x in 1..(cols - 1) {
            tmp[row + x] = src[row + x - 1] | src[row + x] | src[row + x + 1];
        }
        tmp[row + cols - 1] = src[row + cols - 2] | src[row + cols - 1];
    }

    if rows == 1 {
        dst.copy_from_slice(&tmp);
        return dst;
    }

    for x in 0..cols {
        dst[x] = tmp[x] | tmp[cols + x];
    }
    for y in 1..(rows - 1) {
        let prev = (y - 1) * cols;
        let curr = y * cols;
        let next = (y + 1) * cols;
        for x in 0..cols {
            dst[curr + x] = tmp[prev + x] | tmp[curr + x] | tmp[next + x];
        }
    }
    let last = (rows - 1) * cols;
    let before = (rows - 2) * cols;
    for x in 0..cols {
        dst[last + x] = tmp[before + x] | tmp[last + x];
    }
    dst
}

const NEIGHBOR_DI: [i32; 8] = [0, -1, -1, -1, 0, 1, 1, 1];
const NEIGHBOR_DJ: [i32; 8] = [1, 1, 0, -1, -1, -1, 0, 1];
const OFFSET_TO_ID: [i32; 9] = [3, 2, 1, 4, -1, 0, 5, 6, 7];

#[inline]
fn neighbor_index_to_id(i0: i32, j0: i32, i: i32, j: i32) -> i32 {
    let idx = (i - i0 + 1) * 3 + (j - j0 + 1);
    if (0..9).contains(&idx) {
        OFFSET_TO_ID[idx as usize]
    } else {
        -1
    }
}

#[inline]
fn cw_non0(f: &[i32], w: i32, i0: i32, j0: i32, i: i32, j: i32, offset: i32) -> Option<(i32, i32)> {
    let id = neighbor_index_to_id(i0, j0, i, j);
    for k in 0..8 {
        let kk = ((id - offset - k) & 7) as usize;
        let i1 = i0 + NEIGHBOR_DI[kk];
        let j1 = j0 + NEIGHBOR_DJ[kk];
        if f[(i1 * w + j1) as usize] != 0 {
            return Some((i1, j1));
        }
    }
    None
}

#[inline]
fn ccw_non0(f: &[i32], w: i32, i0: i32, j0: i32, i: i32, j: i32, offset: i32) -> Option<(i32, i32)> {
    let id = neighbor_index_to_id(i0, j0, i, j);
    for k in 0..8 {
        let kk = ((k + id + offset) & 7) as usize;
        let i1 = i0 + NEIGHBOR_DI[kk];
        let j1 = j0 + NEIGHBOR_DJ[kk];
        if f[(i1 * w + j1) as usize] != 0 {
            return Some((i1, j1));
        }
    }
    None
}

struct Contour {
    points: Vec<PointF>,
    parent: i32,
    is_hole: bool,
}

/// Suzuki & Abe (1985) outer contour finder, returning simplified outer polygons.
pub fn find_outer_contours(binary: &[u8], rows: usize, cols: usize) -> Vec<Vec<PointF>> {
    if rows < 3 || cols < 3 {
        return Vec::new();
    }
    let w = cols as i32;
    let h = rows as i32;
    let mut f: Vec<i32> = binary.iter().map(|&b| b as i32).collect();

    // Zero border pixels
    for i in 1..(h - 1) {
        f[(i * w) as usize] = 0;
        f[(i * w + w - 1) as usize] = 0;
    }
    for j in 0..w {
        f[j as usize] = 0;
        f[((h - 1) * w + j) as usize] = 0;
    }

    let mut nbd: i32 = 1;
    let mut contours: Vec<Contour> = Vec::new();

    for i in 1..(h - 1) {
        let mut lnbd: i32 = 1;
        for j in 1..(w - 1) {
            let cur = f[(i * w + j) as usize];
            if cur == 0 {
                continue;
            }
            let (i2_start, j2_start, is_hole);
            if cur == 1 && f[(i * w + j - 1) as usize] == 0 {
                nbd += 1;
                i2_start = i;
                j2_start = j - 1;
                is_hole = false;
            } else if cur >= 1 && f[(i * w + j + 1) as usize] == 0 {
                nbd += 1;
                i2_start = i;
                j2_start = j + 1;
                is_hole = true;
                if cur > 1 {
                    lnbd = cur;
                }
            } else {
                if cur != 1 {
                    lnbd = cur.abs();
                }
                continue;
            }

            let b0_idx = (lnbd - 2) as usize;
            let parent = if lnbd >= 2 && b0_idx < contours.len() {
                let b0 = &contours[b0_idx];
                if b0.is_hole {
                    if is_hole { b0.parent } else { lnbd }
                } else if is_hole {
                    lnbd
                } else {
                    b0.parent
                }
            } else if is_hole {
                lnbd
            } else {
                0
            };

            let mut pts = vec![PointF::new(j as f32, i as f32)];

            let Some((i1, j1)) = cw_non0(&f, w, i, j, i2_start, j2_start, 0) else {
                f[(i * w + j) as usize] = -nbd;
                lnbd = nbd;
                contours.push(Contour { points: pts, parent, is_hole });
                continue;
            };

            let mut i2 = i1;
            let mut j2 = j1;
            let mut i3 = i;
            let mut j3 = j;

            loop {
                let Some((i4, j4)) = ccw_non0(&f, w, i3, j3, i2, j2, 1) else {
                    break;
                };
                pts.push(PointF::new(j4 as f32, i4 as f32));

                if f[(i3 * w + j3 + 1) as usize] == 0 {
                    f[(i3 * w + j3) as usize] = -nbd;
                } else if f[(i3 * w + j3) as usize] == 1 {
                    f[(i3 * w + j3) as usize] = nbd;
                }

                if i4 == i && j4 == j && i3 == i1 && j3 == j1 {
                    let v = f[(i * w + j) as usize];
                    if v != 1 {
                        lnbd = v.abs();
                    }
                    break;
                }
                i2 = i3;
                j2 = j3;
                i3 = i4;
                j3 = j4;
            }

            contours.push(Contour { points: pts, parent, is_hole });
        }
    }

    contours
        .into_iter()
        .filter(|c| !c.is_hole)
        .map(|c| approx_poly_dp(&c.points, 1.0))
        .collect()
}

fn point_dist_to_seg_sq(p: PointF, p0: PointF, p1: PointF) -> f32 {
    let c = p1.x - p0.x;
    let d = p1.y - p0.y;
    let len_sq = c * c + d * d;
    let (xx, yy) = if len_sq != 0.0 {
        let param = ((p.x - p0.x) * c + (p.y - p0.y) * d) / len_sq;
        if param <= 0.0 {
            (p0.x, p0.y)
        } else if param >= 1.0 {
            (p1.x, p1.y)
        } else {
            (p0.x + param * c, p0.y + param * d)
        }
    } else {
        (p0.x, p0.y)
    };
    let dx = p.x - xx;
    let dy = p.y - yy;
    dx * dx + dy * dy
}

pub fn approx_poly_dp(polyline: &[PointF], epsilon: f32) -> Vec<PointF> {
    if polyline.len() <= 2 {
        return polyline.to_vec();
    }
    let mut out = Vec::with_capacity(polyline.len().min(32));
    out.push(polyline[0]);
    dp_core(polyline, 0, polyline.len() - 1, epsilon * epsilon, &mut out);
    out.push(polyline[polyline.len() - 1]);
    out
}

fn dp_core(poly: &[PointF], start: usize, end: usize, eps_sq: f32, out: &mut Vec<PointF>) {
    if end - start <= 1 {
        return;
    }
    let first = poly[start];
    let last = poly[end];
    let mut dmax_sq = 0.0f32;
    let mut argmax = start;
    for (i, &pt) in poly.iter().enumerate().take(end).skip(start + 1) {
        let d_sq = point_dist_to_seg_sq(pt, first, last);
        if d_sq > dmax_sq {
            dmax_sq = d_sq;
            argmax = i;
        }
    }
    if dmax_sq > eps_sq && argmax > start {
        dp_core(poly, start, argmax, eps_sq, out);
        out.push(poly[argmax]);
        dp_core(poly, argmax, end, eps_sq, out);
    }
}

fn ccw(a: PointF, b: PointF, c: PointF) -> bool {
    (b.x - a.x) * (c.y - a.y) > (b.y - a.y) * (c.x - a.x)
}

fn convex_hull(points: &[PointF]) -> Vec<PointF> {
    if points.len() < 3 {
        return points.to_vec();
    }
    let mut sorted = points.to_vec();
    sorted.sort_by(|a, b| {
        a.x.total_cmp(&b.x).then_with(|| a.y.total_cmp(&b.y))
    });
    sorted.dedup_by(|a, b| a.x == b.x && a.y == b.y);
    if sorted.len() <= 2 {
        return sorted;
    }

    let mut hull = Vec::with_capacity(sorted.len() * 2);
    for &p in &sorted {
        while hull.len() >= 2 && !ccw(hull[hull.len() - 2], hull[hull.len() - 1], p) {
            hull.pop();
        }
        hull.push(p);
    }
    let lower_len = hull.len() + 1;
    for &p in sorted.iter().rev().skip(1) {
        while hull.len() >= lower_len && !ccw(hull[hull.len() - 2], hull[hull.len() - 1], p) {
            hull.pop();
        }
        hull.push(p);
    }
    hull.pop();
    hull
}

/// Computes the oriented minimum-area rectangle (ordered TL, TR, BR, BL) and its (min_side, width, height).
pub fn get_mini_box(contour: &[PointF]) -> Option<([PointF; 4], f32, f32, f32)> {
    let hull = convex_hull(contour);
    if hull.len() < 3 {
        return None;
    }

    let n = hull.len();
    let mut min_area = f32::INFINITY;
    let mut best = [PointF::default(); 4];
    let mut found = false;

    for k in 0..n {
        let pk = hull[k];
        let pj = hull[(k + 1) % n];
        let vx = pj.x - pk.x;
        let vy = pj.y - pk.y;
        let denom = vx * vx + vy * vy;
        if denom == 0.0 {
            continue;
        }
        let r = 1.0 / denom;

        let mut tmin = 1.0f32;
        let mut tmax = 0.0f32;
        let mut smax = 0.0f32;
        let mut r0 = PointF::default();
        let mut r1 = PointF::default();
        let mut q = PointF::default();
        let mut l: Option<usize> = None;

        for (j, &p) in hull.iter().enumerate() {
            let ux = p.x - pk.x;
            let uy = p.y - pk.y;
            let t = (ux * vx + uy * vy) * r;
            let ptx = t * vx + pk.x;
            let pty = t * vy + pk.y;
            let dx = ptx - p.x;
            let dy = pty - p.y;
            let s = dx * dx + dy * dy;

            if t < tmin {
                tmin = t;
                r0 = PointF::new(ptx, pty);
            }
            if t > tmax {
                tmax = t;
                r1 = PointF::new(ptx, pty);
            }
            if s > smax {
                smax = s;
                q = PointF::new(ptx, pty);
                l = Some(j);
            }
        }

        if let Some(li) = l {
            let pl = hull[li];
            let ox = pl.x - q.x;
            let oy = pl.y - q.y;
            let r2 = PointF::new(r1.x + ox, r1.y + oy);
            let r3 = PointF::new(r0.x + ox, r0.y + oy);
            let ex = r1.x - r0.x;
            let ey = r1.y - r0.y;
            let area_sq = (ex * ex + ey * ey) * smax;
            if area_sq < min_area {
                min_area = area_sq;
                best = [r2, r3, r1, r0];
                found = true;
            }
        }
    }

    if !found {
        return None;
    }

    let w = ((best[2].x - best[3].x).powi(2) + (best[2].y - best[3].y).powi(2)).sqrt();
    let h = ((best[2].x - best[0].x).powi(2) + (best[2].y - best[0].y).powi(2)).sqrt();
    if w.is_nan() || h.is_nan() {
        return None;
    }
    let min_side = w.min(h);

    best.sort_by(|a, b| a.x.total_cmp(&b.x));
    let (i1, i4) = if best[1].y > best[0].y { (0, 1) } else { (1, 0) };
    let (i2, i3) = if best[3].y > best[2].y { (2, 3) } else { (3, 2) };
    Some(([best[i1], best[i2], best[i3], best[i4]], min_side, w, h))
}

/// Exact scanline polygon fill scoring directly on the float probability map.
pub fn get_score_fast(contour: &[PointF], pred: &[f32], cols: usize, rows: usize) -> f32 {
    let n = contour.len();
    if n < 3 {
        return 0.0;
    }
    let mut min_y = f32::MAX;
    let mut max_y = f32::MIN;
    for &p in contour {
        min_y = min_y.min(p.y);
        max_y = max_y.max(p.y);
    }
    let y_start = (min_y.floor() as i32).clamp(0, rows as i32 - 1) as usize;
    let y_end = (max_y.ceil() as i32).clamp(0, rows as i32 - 1) as usize;

    let mut xs = Vec::with_capacity(n.min(64));
    let mut sum = 0.0f64;
    let mut count = 0usize;

    for y in y_start..=y_end {
        let scan_y = y as f32 + 0.5;
        xs.clear();
        let mut j = n - 1;
        for i in 0..n {
            let yi = contour[i].y;
            let yj = contour[j].y;
            if (yi <= scan_y && yj > scan_y) || (yj <= scan_y && yi > scan_y) {
                let xi = contour[i].x;
                let xj = contour[j].x;
                xs.push(xi + (scan_y - yi) * (xj - xi) / (yj - yi));
            }
            j = i;
        }
        if xs.len() < 2 {
            continue;
        }
        xs.sort_by(|a, b| a.total_cmp(b));
        let row_off = y * cols;
        for pair in xs.chunks_exact(2) {
            let x0 = ((pair[0] - 0.5).ceil() as i32).clamp(0, cols as i32 - 1) as usize;
            let x1 = ((pair[1] - 0.5).floor() as i32).clamp(0, cols as i32 - 1) as usize;
            if x0 <= x1 {
                for &v in &pred[row_off + x0..=row_off + x1] {
                    sum += v as f64;
                    count += 1;
                }
            }
        }
    }

    if count == 0 { 0.0 } else { (sum / count as f64) as f32 }
}

/// Outward rectangle unclipping matching DBNet `area * unclip_ratio / perimeter`.
/// Because `box4` is already an oriented rectangle [TL, TR, BR, BL], exact outward expansion
/// along its two orthogonal edge unit vectors is closed-form and O(1).
pub fn unclip_box(box4: &[PointF; 4], width: f32, height: f32, unclip_ratio: f32) -> Option<[PointF; 4]> {
    if width.is_nan() || height.is_nan() || (width < 1.001 && height < 1.001) {
        return None;
    }
    let area = (width * height).abs();
    let perimeter = 2.0 * (width + height);
    if perimeter <= 0.0 {
        return None;
    }
    let d = area * unclip_ratio / perimeter;

    let ux_raw = box4[1].x - box4[0].x;
    let uy_raw = box4[1].y - box4[0].y;
    let u_len = (ux_raw * ux_raw + uy_raw * uy_raw).sqrt();
    let vx_raw = box4[3].x - box4[0].x;
    let vy_raw = box4[3].y - box4[0].y;
    let v_len = (vx_raw * vx_raw + vy_raw * vy_raw).sqrt();
    if u_len < 1e-4 || v_len < 1e-4 {
        return None;
    }
    let ux = (ux_raw / u_len) * d;
    let uy = (uy_raw / u_len) * d;
    let vx = (vx_raw / v_len) * d;
    let vy = (vy_raw / v_len) * d;

    Some([
        PointF::new(box4[0].x - ux - vx, box4[0].y - uy - vy),
        PointF::new(box4[1].x + ux - vx, box4[1].y + uy - vy),
        PointF::new(box4[2].x + ux + vx, box4[2].y + uy + vy),
        PointF::new(box4[3].x - ux + vx, box4[3].y - uy + vy),
    ])
}

pub fn sort_boxes_reading_order<T>(boxes: &mut [( [PointI; 4], T )]) {
    if boxes.len() < 2 {
        return;
    }
    boxes.sort_by_key(|(pts, _)| pts[0].y);
    let mut line_ids = vec![0usize; boxes.len()];
    for i in 1..boxes.len() {
        let dy = boxes[i].0[0].y - boxes[i - 1].0[0].y;
        line_ids[i] = if dy >= 10 { line_ids[i - 1] + 1 } else { line_ids[i - 1] };
    }
    let mut order: Vec<usize> = (0..boxes.len()).collect();
    order.sort_by_key(|&i| (line_ids[i], boxes[i].0[0].x));
    // Reorder in-place using a permutation
    let mut visited = vec![false; boxes.len()];
    for i in 0..boxes.len() {
        if visited[i] || order[i] == i {
            continue;
        }
        let mut cur = i;
        while !visited[order[cur]] {
            let next = order[cur];
            visited[cur] = true;
            if next != i {
                boxes.swap(cur, next);
            }
            cur = next;
        }
        visited[cur] = true;
    }
}
