//! Recover short wrapped desktop labels from the existing DB probability map.
//! All changes happen before recognition. No inference is run here.
use super::{PointI, RawBgraImage, ScaleParam, TextLine};

type Detection = ([PointI; 4], f32);
const MAX_DIGITS: usize = 4;
const MIN_PEAK: f32 = 0.015;

// Real detection scores are nonnegative. Only supplemental boxes carry
// a negative peak, so they can be sorted with the row and strictly filtered.
pub(super) fn accepts(t: &TextLine, score: f32) -> bool {
    score >= 0.
        || (matches!(t.chars.as_slice(), [s] if s.len()==1 && s.as_bytes()[0].is_ascii_digit())
            && t.char_scores.first().is_some_and(|&p| p >= 0.99))
}

/// Preserve native glyphs on small crops when block alignment would shrink
/// both axes by over 1/16 and the more affected axis by over 1/8.
/// Keep the original sampling grid for portrait documents and larger frames.
pub(super) fn needs_padding(scale: ScaleParam, max_side: i32) -> bool {
    let (x, y) = (scale.scale_width, scale.scale_height);
    scale.src_width >= scale.src_height
        && scale.src_width <= max_side
        && x.max(y) < 15. / 16.
        && x.min(y) < 7. / 8.
}

pub(super) fn padded(im: &RawBgraImage) -> (RawBgraImage, ScaleParam) {
    let width = im.width.next_multiple_of(32);
    let height = im.height.next_multiple_of(32);
    let stride = width as usize * 4;
    let mut data = vec![128; stride * height as usize];
    for (src, dst) in im
        .data
        .chunks(im.stride)
        .zip(data.chunks_mut(stride))
        .take(im.height as usize)
    {
        let bytes = im.width as usize * 4;
        dst[..bytes].copy_from_slice(&src[..bytes]);
    }
    let scale = ScaleParam {
        src_width: im.width as i32,
        src_height: im.height as i32,
        dst_width: width as i32,
        dst_height: height as i32,
        scale_width: 1.,
        scale_height: 1.,
    };
    (
        RawBgraImage {
            width,
            height,
            stride,
            data,
        },
        scale,
    )
}

pub(super) fn refine(
    boxes: &mut Vec<Detection>,
    im: &RawBgraImage,
    pred: &[f32],
    scale: ScaleParam,
) {
    let w = im.width as usize;
    let h = im.height as usize;
    if scale.scale_width == 1. && scale.scale_height == 1. {
        split_conflicts(boxes, im, pred, w, h, scale);
    }
    propose(boxes, pred, w, h, scale);
}
fn bounds(q: &[PointI; 4]) -> (i32, i32, i32, i32) {
    (
        q.iter().map(|p| p.x).min().unwrap(),
        q.iter().map(|p| p.y).min().unwrap(),
        q.iter().map(|p| p.x).max().unwrap(),
        q.iter().map(|p| p.y).max().unwrap(),
    )
}
fn rect(x: i32, y: i32, rx: i32, ry: i32) -> [PointI; 4] {
    [
        PointI::new(x - rx, y - ry),
        PointI::new(x + rx, y - ry),
        PointI::new(x + rx, y + ry),
        PointI::new(x - rx, y + ry),
    ]
}
// Search below a label for a compact local maximum. Use detector
// coordinates for the map and source coordinates for the crop.
fn propose(boxes: &mut Vec<Detection>, pred: &[f32], w: usize, h: usize, scale: ScaleParam) {
    let sx = scale.scale_width;
    let sy = scale.scale_height;
    let mut props = vec![];
    let val = |x: i32, y: i32| pred[y as usize * w + x as usize];
    for (q, score) in boxes.iter() {
        let (l, t, r, b) = bounds(q);
        let height = b - t;
        let width = r - l;
        if !(14..=42).contains(&height)
            || width < height * 2
            || width > height * 12
            || *score < 0.55
        {
            continue;
        }
        let cx = ((l + r) as f32 * 0.5 * sx).round() as i32;
        let dh = (height as f32 * sy).round() as i32;
        let bottom = (b as f32 * sy).round() as i32;
        // Wide detections often include some of the following row.
        let wide = width >= height * 5;
        let search = if wide { width * 3 / 10 } else { width / 2 };
        let x0 = (cx - (search as f32 * sx) as i32).max(2);
        let x1 = (cx + (search as f32 * sx) as i32).min(w as i32 - 3);
        let y0 = (bottom + if wide { -dh / 6 } else { dh / 6 }).max(2);
        let y1 = (bottom + dh * 3 / 4).min(h as i32 - 3);
        let (mut x, mut y, mut peak) = (0, 0, 0.0f32);
        for yy in y0..=y1 {
            for xx in x0..=x1 {
                let p = val(xx, yy);
                if p > peak {
                    peak = p;
                    x = xx;
                    y = yy;
                }
            }
        }
        if peak < MIN_PEAK {
            continue;
        }
        let gate = (peak * 0.30).min(0.30);
        let d = (dh / 3).max(4);
        let (mut left, mut right, mut top, mut bot) = (x, x, y, y);
        let mut n = 0;
        for yy in (y - d).max(y0 - 2)..=(y + d).min(h as i32 - 1) {
            for xx in (x - d).max(0)..=(x + d).min(w as i32 - 1) {
                if val(xx, yy) >= gate {
                    left = left.min(xx);
                    right = right.max(xx);
                    top = top.min(yy);
                    bot = bot.max(yy);
                    n += 1;
                }
            }
        }
        if n < 3 || right - left > dh / 2 || bot - top > dh * 2 / 3 || right - left > bot - top + 3
        {
            continue;
        }
        let px = (((left + right + 1) as f32 * 0.5) / sx).round() as i32;
        let py = (((top + bot + 1) as f32 * 0.5) / sy).round() as i32;
        let mut ry = ((height as f32 * 0.34).round() as i32).max(6);
        if wide && py - b < height / 6 {
            ry = ry
                .min(((bot - top + 1) as f32 / sy).round() as i32 + 1)
                .max(6);
        }
        let rx = (ry * 4 + 2) / 5;
        if px - rx < 0
            || px + rx >= scale.src_width
            || py - ry < 0
            || py + ry >= scale.src_height
            || (!wide && py - b < height / 6)
        {
            continue;
        }
        if boxes.iter().any(|(a, _)| {
            if wide && std::ptr::eq(a, q) {
                return false;
            }
            let (x0, y0, x1, y1) = bounds(a);
            px >= x0 - rx / 2 && px <= x1 + rx / 2 && py >= y0 - ry / 3 && py <= y1 + ry / 3
        }) {
            continue;
        }
        props.push((rect(px, py, rx, ry), -peak));
    }
    props.sort_by(|a, b| a.1.total_cmp(&b.1));
    let mut extra = boxes.iter().filter(|q| q.1 < 0.0).count();
    for p in props {
        if extra >= MAX_DIGITS {
            break;
        }
        if boxes.iter().any(|q| {
            q.1 < 0.0 && (q.0[0].x - p.0[0].x).abs() < 8 && (q.0[0].y - p.0[0].y).abs() < 8
        }) {
            continue;
        }
        boxes.push(p);
        extra += 1;
    }
}
// Estimate a text band and whitespace gaps on already available detector input.
// Nothing in this helper performs inference.
struct Band {
    top: i32,
    bottom: i32,
    pieces: Vec<(i32, i32)>,
}
fn band(im: &RawBgraImage, q: &[PointI; 4]) -> Option<Band> {
    let (l, t, r, b) = bounds(q);
    let h = b - t;
    let w = r - l;
    if !(20..=64).contains(&h) || w < 3 * h || w > 12 * h || (q[1].y - q[0].y).abs() > h / 5 {
        return None;
    }
    let gray = |x: i32, y: i32| -> i32 {
        let p = y as usize * im.stride + 4 * x as usize;
        (29 * im.data[p] as i32 + 150 * im.data[p + 1] as i32 + 77 * im.data[p + 2] as i32 + 128)
            >> 8
    };
    let mut rows = [0; 64];
    let mut best = 0;
    for y in t..b {
        let mut prev = gray(l, y);
        let mut edges = 0;
        for x in l + 1..r {
            let cur = gray(x, y);
            edges += ((cur - prev).abs() >= 64) as i32;
            prev = cur;
        }
        rows[(y - t) as usize] = edges;
        best = best.max(edges);
    }
    if best < w / 10 {
        return None;
    }
    let cut = (best / 4).max(4);
    let top = t + rows.iter().position(|&v| v >= cut)? as i32;
    let bottom = t + 1 + rows.iter().rposition(|&v| v >= cut)? as i32;
    let ink = bottom - top;
    if ink < 6 || w < ink * 12 || ink * 2 > h || (top + bottom - t - b).abs() > h / 3 {
        return None;
    }
    let mut pieces = Vec::new();
    let (mut start, mut end) = (-1, -1);
    for x in l..r {
        let (mut hi, mut lo) = (0, 255);
        for y in (top - 1).max(t)..(bottom + 1).min(b) {
            let z = gray(x, y);
            hi = hi.max(z);
            lo = lo.min(z);
        }
        if hi - lo < 85 {
            continue;
        }
        if start < 0 {
            start = x;
        } else if x - end > ink {
            if end + 1 - start >= ink * 2 {
                pieces.push((start, end + 1));
            }
            start = x;
        }
        end = x;
    }
    if end + 1 - start >= ink * 2 {
        pieces.push((start, end + 1));
    }
    if pieces.len() < 3 || pieces.len() > 6 || pieces.iter().map(|p| p.1 - p.0).sum::<i32>() * 2 < w
    {
        return None;
    }
    Some(Band {
        top,
        bottom,
        pieces,
    })
}
fn box_at(l: i32, t: i32, r: i32, b: i32) -> [PointI; 4] {
    [
        PointI::new(l, t),
        PointI::new(r, t),
        PointI::new(r, b),
        PointI::new(l, b),
    ]
}
fn split_conflicts(
    boxes: &mut Vec<Detection>,
    im: &RawBgraImage,
    pred: &[f32],
    w: usize,
    h: usize,
    scale: ScaleParam,
) {
    // Only a very large, approximately square interfering detection
    // warrants inspecting individual pixels for whitespace between labels.
    let mut edits = Vec::new();
    let mut candidates = Vec::new();
    let mut remove = Vec::<usize>::new();
    for (i, (q, score)) in boxes.iter().enumerate() {
        let (l0, t0, r0, b0) = bounds(q);
        if !(20..=64).contains(&(b0 - t0)) || r0 - l0 < 3 * (b0 - t0) {
            continue;
        }
        if !boxes.iter().any(|(other, _)| {
            let (a, u, c, d) = bounds(other);
            let bh = d - u;
            let bw = c - a;
            bh >= (b0 - t0) * 3
                && bw >= bh / 2
                && bw <= bh * 2
                && (bh as i64 * bw as i64) * 4 >= (scale.src_width as i64 * scale.src_height as i64)
                && a < r0
                && c > l0
                && u < t0
                && d > b0
        }) {
            continue;
        }
        let Some(line) = band(im, q) else {
            continue;
        };
        let ink = line.bottom - line.top;
        let (l, t, r, b) = bounds(q);
        let related = |other: &[PointI; 4]| {
            let (a, u, c, d) = bounds(other);
            let bh = d - u;
            let bw = c - a;
            bh >= ink * 12
                && bh >= (b - t) * 3
                && bw >= bh / 2
                && bw <= bh * 2
                && (bh as i64 * bw as i64) * 4 >= (scale.src_width as i64 * scale.src_height as i64)
                && u + bh / 5 < line.top
                && d - bh / 5 > line.bottom
                && line.pieces.iter().any(|&(p, z)| p > a && z < c)
        };
        if !boxes.iter().any(|(other, _)| related(other)) {
            continue;
        }
        let mut best = None;
        let mut strength = 0f32;
        for &(left, right) in &line.pieces {
            let mid = (left + right) / 2;
            let dist = ((right - left) / 4).min(ink * 2);
            let y0 = line.bottom + ink / 2;
            let y1 = (line.bottom + 2 * ink).min(h as i32 - 1);
            let (mut peak, mut xx, mut yy) = (0f32, 0, 0);
            for y in y0..=y1 {
                for x in mid - dist..=mid + dist {
                    let p = pred[y as usize * w + x as usize];
                    if p > peak {
                        peak = p;
                        xx = x;
                        yy = y;
                    }
                }
            }
            if peak < MIN_PEAK || peak < strength {
                continue;
            }
            let gate = (peak * 0.30).min(0.30);
            let d = ink * 2 / 3;
            let (mut x0, mut x1, mut ya, mut yb, mut n) = (xx, xx, yy, yy, 0);
            for y in (yy - d).max(y0)..=(yy + d).min(h as i32 - 1) {
                for x in (xx - d).max(0)..=(xx + d).min(w as i32 - 1) {
                    if pred[y as usize * w + x as usize] >= gate {
                        n += 1;
                        x0 = x0.min(x);
                        x1 = x1.max(x);
                        ya = ya.min(y);
                        yb = yb.max(y);
                    }
                }
            }
            if n < 3 || x1 - x0 > ink || yb - ya > ink * 4 / 3 || x1 - x0 > yb - ya + 3 {
                continue;
            }
            let rx = (ink * 5 / 9).max(5);
            let ry = (ink * 2 / 3).max(6);
            let px = (x0 + x1 + 2) / 2;
            let py = (ya + yb + 2) / 2;
            if px - rx < 0
                || py - ry < 0
                || px + rx >= scale.src_width
                || py + ry >= scale.src_height
            {
                continue;
            }
            if boxes.iter().enumerate().any(|(j, (other, _))| {
                if i == j {
                    return false;
                }
                let (a, b, c, d) = bounds(other);
                if related(other) {
                    return false;
                }
                px >= a - rx / 2 && px <= c + rx / 2 && py >= b - ry / 3 && py <= d + ry / 3
            }) {
                continue;
            }
            strength = peak;
            best = Some((rect(px, py, rx, ry), -peak));
        }
        let Some(digit) = best else { continue };
        if candidates.len() >= MAX_DIGITS {
            break;
        }
        candidates.push(digit);
        // A competing, oversized background contour can be decoded as a
        // spurious word. Only discard it once a split and a digit agree.
        for (j, (other, _)) in boxes.iter().enumerate() {
            if related(other) {
                remove.push(j);
            }
        }
        let margin = (ink + 1) / 2;
        let top = (line.top - margin).max(t);
        let bottom = (line.bottom + margin).min(b);
        let repl = line
            .pieces
            .iter()
            .map(|&(x0, x1)| {
                (
                    box_at((x0 - margin).max(l), top, (x1 + margin).min(r), bottom),
                    *score,
                )
            })
            .collect::<Vec<_>>();
        edits.push((i, repl));
    }
    remove.sort_unstable();
    remove.dedup();
    for idx in remove {
        edits.push((idx, vec![]));
    }
    edits.sort_by_key(|v| v.0);
    for (i, replacements) in edits.into_iter().rev() {
        boxes.splice(i..=i, replacements);
    }
    boxes.extend(candidates);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_large_gap_separates_latin_labels_in_one_crop() {
        use crate::ocr::{TextBlock, WordBox, build_document};
        let read = |gap| {
            let word = |text: &str, cx| WordBox {
                text: text.into(),
                score: 1.0,
                box_points: rect(cx, 15, 20, 10),
                characters: None,
            };
            let block = TextBlock {
                text: "RancherAI".into(),
                chars: Vec::new(),
                char_scores: Vec::new(),
                word_results: Some(vec![word("Rancher", 20), word("AI", 60 + gap)]),
            };
            build_document(&[block]).text
        };
        assert_eq!(read(20), "Rancher AI");
        assert_eq!(read(2), "RancherAI");
    }

    #[test]
    fn only_small_heavily_reduced_frames_get_padding() {
        let scaled = |w, h| ScaleParam::scaled(w, h, w.max(h).min(2048), false);
        assert!(needs_padding(scaled(697, 342), 2048));
        assert!(!needs_padding(scaled(342, 697), 2048));
        assert!(!needs_padding(scaled(864, 1296), 2048));
        assert!(!needs_padding(scaled(2352, 499), 2048));
        assert!(!needs_padding(scaled(1920, 1080), 2048));
        assert!(!needs_padding(scaled(697, 342), 0));
    }

    #[test]
    fn padding_preserves_coordinates_pixels_and_strided_rows() {
        let image = RawBgraImage {
            width: 33,
            height: 35,
            stride: 140,
            data: vec![79; 140 * 35],
        };
        let (out, s) = padded(&image);
        assert_eq!((out.width, out.height), (64, 64));
        assert_eq!((s.scale_width, s.scale_height), (1., 1.));
        assert_eq!((s.src_width, s.src_height), (33, 35));
        for y in 0..64 {
            let line = &out.data[y * out.stride..(y + 1) * out.stride];
            let n = if y < 35 { 132 } else { 0 };
            assert!(line[..n].iter().all(|&v| v == 79));
            assert!(line[n..].iter().all(|&v| v == 128));
        }
    }

    #[test]
    fn supplemental_boxes_accept_only_one_confident_digit() {
        let mut t = TextLine {
            chars: vec!["2".into()],
            char_scores: vec![0.99],
            char_cols: vec![0],
            col_count: 1,
            line_txt_len: 1.,
        };
        assert!(accepts(&t, -0.08));
        t.char_scores[0] = 0.989;
        assert!(!accepts(&t, -0.08));
        t.char_scores[0] = 1.;
        t.chars[0] = "O".into();
        assert!(!accepts(&t, -0.08));
        assert!(accepts(&t, 0.7));
        t.chars[0] = "20".into();
        assert!(!accepts(&t, -0.08));
    }

    #[test]
    fn weak_peaks_use_existing_map_without_duplicates_or_unbounded_crops() {
        let mut pred = vec![0.; 640 * 96];
        let mut boxes = Vec::new();
        let scale = ScaleParam::scaled(640, 96, 640, false);
        for i in 0..6 {
            let x = 50 + i * 100;
            boxes.push((rect(x, 30, 35, 10), 0.9));
            for y in 47..=50 {
                for dx in -1..=1 {
                    pred[y * 640 + (x + dx) as usize] = 0.06;
                }
            }
        }
        let mut baseline = boxes.clone();
        propose(&mut baseline, &vec![0.; 640 * 96], 640, 96, scale);
        assert_eq!(baseline.len(), 6);
        boxes.push((rect(50, 48, 5, 6), 0.8));
        propose(&mut boxes, &pred, 640, 96, scale);
        assert_eq!(boxes.len(), 7 + MAX_DIGITS);
        assert!(
            boxes[7..]
                .iter()
                .all(|(q, score)| q[0].x > 100 && *score < 0.)
        );
    }

    #[test]
    fn background_detection_alone_cannot_remove_text() {
        let im = RawBgraImage {
            width: 320,
            height: 160,
            stride: 1280,
            data: vec![128; 1280 * 160],
        };
        let mut boxes = vec![(rect(176, 79, 98, 79), 0.7), (rect(134, 68, 110, 16), 0.8)];
        let scale = ScaleParam::scaled(320, 160, 320, false);
        refine(&mut boxes, &im, &vec![0.; 320 * 160], scale);
        assert_eq!(boxes.len(), 2);
    }
}
