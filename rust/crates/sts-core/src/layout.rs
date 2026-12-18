use crate::models::{OcrWord, PointI, RectI};
use crate::selection::OcrHit;
use crate::text;

#[derive(Debug, Clone)]
pub struct TextGroup {
    pub word_indices: Vec<usize>,
    pub bounds: RectI,
    pub text: String,
}

struct Segment {
    row: usize,
    words: Vec<usize>,
    bounds: RectI,
}

pub fn build_text_groups(hits: &[OcrHit]) -> Vec<TextGroup> {
    if hits.is_empty() {
        return Vec::new();
    }

    let mut order: Vec<usize> = (0..hits.len()).collect();
    order.sort_by(|&a, &b| {
        center_y(word_box(&hits[a].word))
            .partial_cmp(&center_y(word_box(&hits[b].word)))
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let mut rows: Vec<Vec<usize>> = Vec::new();
    for idx in order {
        let b = word_box(&hits[idx].word);
        if let Some(row) = rows.iter_mut().find(|r| same_row(word_box(&hits[r[0]].word), b)) {
            row.push(idx);
        } else {
            rows.push(vec![idx]);
        }
    }

    let mut segments: Vec<Segment> = Vec::new();
    for (row_idx, row) in rows.iter_mut().enumerate() {
        row.sort_by_key(|&i| word_box(&hits[i].word).left());
        let mut current: Option<usize> = None;
        for &idx in row.iter() {
            let b = word_box(&hits[idx].word);
            let (gap, prev_h) = match current {
                Some(seg_i) => (b.left() - segments[seg_i].bounds.right(), segments[seg_i].bounds.height),
                None => (i32::MAX, b.height),
            };
            let max_gap = ((b.height.min(prev_h) as f64) * 0.75).round() as i32;
            let max_gap = max_gap.max(12);
            if current.is_none() || gap > max_gap {
                segments.push(Segment {
                    row: row_idx,
                    words: vec![idx],
                    bounds: b,
                });
                current = Some(segments.len() - 1);
            } else if let Some(seg_i) = current {
                segments[seg_i].bounds = segments[seg_i].bounds.union(b);
                segments[seg_i].words.push(idx);
            }
        }
    }

    let mut parent: Vec<usize> = (0..segments.len()).collect();
    for row in 0..rows.len().saturating_sub(1) {
        let upper: Vec<usize> = (0..segments.len()).filter(|&i| segments[i].row == row).collect();
        let lower: Vec<usize> = (0..segments.len()).filter(|&i| segments[i].row == row + 1).collect();
        for &first in &upper {
            let best_lower = lower
                .iter()
                .map(|&i| (i, link_score(segments[first].bounds, segments[i].bounds)))
                .filter(|&(_, s)| s > 0.0)
                .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
            let Some((sec_idx, _)) = best_lower else {
                continue;
            };
            let best_upper = upper
                .iter()
                .map(|&i| (i, link_score(segments[i].bounds, segments[sec_idx].bounds)))
                .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
            if let Some((rev_idx, _)) = best_upper {
                if rev_idx == first {
                    union(&mut parent, first, sec_idx);
                }
            }
        }
    }

    let mut grouped: std::collections::HashMap<usize, Vec<usize>> = std::collections::HashMap::new();
    for i in 0..segments.len() {
        let r = root(&mut parent, i);
        grouped.entry(r).or_default().push(i);
    }

    let mut result: Vec<TextGroup> = grouped
        .into_values()
        .map(|mut seg_indices| {
            seg_indices.sort_by_key(|&i| (segments[i].row, segments[i].bounds.left()));
            let mut word_indices = Vec::new();
            let mut seen = std::collections::HashSet::new();
            let mut bounds = RectI::default();
            let mut part_strings = Vec::with_capacity(seg_indices.len());
            for si in seg_indices {
                let seg = &segments[si];
                bounds = bounds.union(seg.bounds);
                for &wi in &seg.words {
                    if seen.insert(wi) {
                        word_indices.push(wi);
                    }
                }
                part_strings.push(text::join_words(seg.words.iter().map(|&wi| &hits[wi].word)));
            }
            let joined = text::join_parts(part_strings.iter().map(String::as_str));
            TextGroup {
                word_indices,
                bounds,
                text: joined,
            }
        })
        .collect();

    result.sort_by_key(|g| (g.bounds.top(), g.bounds.left()));
    result
}

pub fn group_at(groups: &[TextGroup], hits: &[OcrHit], point: PointI) -> Option<usize> {
    for (i, hit) in hits.iter().enumerate() {
        let b = word_box(&hit.word).inflate(3, 3);
        if b.contains_pt(point.x, point.y) {
            return groups.iter().position(|g| g.word_indices.contains(&i));
        }
    }
    groups
        .iter()
        .enumerate()
        .filter(|(_, g)| g.bounds.inflate(3, 3).contains_pt(point.x, point.y))
        .min_by_key(|(_, g)| (g.bounds.width as i64) * (g.bounds.height as i64))
        .map(|(i, _)| i)
}

fn word_box(word: &OcrWord) -> RectI {
    word.bounds.to_rect_i32()
}

fn center_y(b: RectI) -> f64 {
    b.top() as f64 + b.height as f64 / 2.0
}

fn same_row(a: RectI, b: RectI) -> bool {
    let overlap = (a.bottom().min(b.bottom()) - a.top().max(b.top())).max(0) as f64;
    overlap >= (a.height.min(b.height) as f64) * 0.45
        && (center_y(a) - center_y(b)).abs() <= (a.height.max(b.height) as f64) * 0.7
}

fn link_score(upper: RectI, lower: RectI) -> f64 {
    let gap = (lower.top() - upper.bottom()) as f64;
    let max_gap = ((upper.height.max(lower.height) as f64) * 0.55).clamp(6.0, 14.0);
    if gap < -((upper.height.min(lower.height) as f64) * 0.5) || gap > max_gap {
        return 0.0;
    }
    let overlap = (upper.right().min(lower.right()) - upper.left().max(lower.left())).max(0) as f64;
    let shared = overlap / (upper.width.min(lower.width).max(1) as f64);
    if shared < 0.55 {
        return 0.0;
    }
    let center_dist =
        ((upper.left() + upper.right()) as f64 / 2.0 - (lower.left() + lower.right()) as f64 / 2.0).abs();
    shared - center_dist / ((upper.width.max(lower.width).max(1) as f64) * 2.0)
}

fn root(parent: &mut [usize], mut v: usize) -> usize {
    while parent[v] != v {
        parent[v] = parent[parent[v]];
        v = parent[v];
    }
    v
}

fn union(parent: &mut [usize], a: usize, b: usize) {
    let ra = root(parent, a);
    let rb = root(parent, b);
    parent[rb] = ra;
}
