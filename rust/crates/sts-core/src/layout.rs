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

    // Detect genuinely vertical lines (e.g. vertical CJK columns) so their words stay grouped
    // vertically top-to-bottom instead of being split across horizontal rows.
    let mut by_line: std::collections::HashMap<usize, Vec<usize>> = std::collections::HashMap::new();
    for (i, h) in hits.iter().enumerate() {
        by_line.entry(h.line_index).or_default().push(i);
    }

    let mut vertical_hit_set: std::collections::HashSet<usize> = std::collections::HashSet::new();
    let mut vertical_groups: Vec<TextGroup> = Vec::new();
    for indices in by_line.values() {
        if indices.len() < 2 {
            continue;
        }
        let mut bounds = RectI::default();
        let mut min_cx = f64::INFINITY;
        let mut max_cx = f64::NEG_INFINITY;
        let mut min_cy = f64::INFINITY;
        let mut max_cy = f64::NEG_INFINITY;
        for &wi in indices {
            let b = word_box(&hits[wi].word);
            bounds = bounds.union(b);
            let cx = b.left() as f64 + b.width as f64 * 0.5;
            let cy = center_y(b);
            min_cx = min_cx.min(cx);
            max_cx = max_cx.max(cx);
            min_cy = min_cy.min(cy);
            max_cy = max_cy.max(cy);
        }
        if (bounds.height as f64) > (bounds.width as f64) * 1.5
            && (max_cy - min_cy) > (max_cx - min_cx) * 1.3
        {
            let mut word_indices = indices.clone();
            word_indices.sort_by(|&a, &b| {
                center_y(word_box(&hits[a].word))
                    .total_cmp(&center_y(word_box(&hits[b].word)))
            });
            for &wi in &word_indices {
                vertical_hit_set.insert(wi);
            }
            let joined = text::join_words(word_indices.iter().map(|&wi| &hits[wi].word));
            vertical_groups.push(TextGroup {
                word_indices,
                bounds,
                text: joined,
            });
        }
    }

    let mut order: Vec<usize> = (0..hits.len())
        .filter(|i| !vertical_hit_set.contains(i))
        .collect();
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
    let mut row_rtl_flags: Vec<bool> = Vec::with_capacity(rows.len());
    for row_idx in 0..rows.len() {
        let (head, tail) = rows.split_at_mut(row_idx + 1);
        let row = &mut head[row_idx];
        row.sort_by_key(|&i| word_box(&hits[i].word).left());
        let is_rtl_row = text::is_predominantly_rtl(row.iter().map(|&i| hits[i].word.text.as_str()));
        row_rtl_flags.push(is_rtl_row);
        // A one-digit continuation under a row of short labels is common
        // on desktops. Narrow the word gap only for the row above it.
        let wrapped_digit = row.len() >= 3 && tail.first().is_some_and(|next| {
            if next.len() != 1 {
                return false;
            }
            let digit = &hits[next[0]].word;
            if digit.text.len() != 1 || !digit.text.as_bytes()[0].is_ascii_digit() {
                return false;
            }
            let below = word_box(digit);
            row.iter().any(|&i| link_score(word_box(&hits[i].word), below) > 0.0)
        });
        let span = if is_rtl_row {
            None
        } else {
            label_span(row, tail.first().map(Vec::as_slice), hits, wrapped_digit)
        };
        let mut current: Option<usize> = None;
        for (k, &idx) in row.iter().enumerate() {
            let b = word_box(&hits[idx].word);
            let (gap, prev_h) = match current {
                Some(seg_i) => (b.left() - segments[seg_i].bounds.right(), segments[seg_i].bounds.height),
                None => (i32::MAX, b.height),
            };
            let max_gap = ((b.height.min(prev_h) as f64) * 0.75).round() as i32;
            let max_gap = if wrapped_digit {
                (b.height.min(prev_h) * 11 / 20).max(6)
            } else {
                max_gap.max(12)
            };
            if current.is_none() || gap > max_gap || span.is_some_and(|(l, r)| k == l || k == r) {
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

    // Reorder words inside RTL segments into logical RTL reading order (preserving embedded LTR runs).
    for seg in &mut segments {
        if row_rtl_flags.get(seg.row).copied().unwrap_or(false) && seg.words.len() > 1 {
            let visual: Vec<(&str, f64)> = seg
                .words
                .iter()
                .map(|&wi| {
                    let b = &hits[wi].word.bounds;
                    (hits[wi].word.text.as_str(), b.x + b.width * 0.5)
                })
                .collect();
            let perm = text::order_rtl_visual_indices(&visual);
            seg.words = perm.into_iter().map(|p| seg.words[p]).collect();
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
            seg_indices.sort_by(|&a, &b| {
                let ra = segments[a].row;
                let rb = segments[b].row;
                if ra != rb {
                    ra.cmp(&rb)
                } else if row_rtl_flags.get(ra).copied().unwrap_or(false) {
                    segments[b].bounds.right().cmp(&segments[a].bounds.right())
                } else {
                    segments[a].bounds.left().cmp(&segments[b].bounds.left())
                }
            });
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
                let seg_text = if row_rtl_flags.get(seg.row).copied().unwrap_or(false) {
                    seg.words
                        .iter()
                        .map(|&wi| hits[wi].word.text.as_str())
                        .collect::<Vec<_>>()
                        .join(" ")
                } else {
                    text::join_words(seg.words.iter().map(|&wi| &hits[wi].word))
                };
                part_strings.push(seg_text);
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

    if !vertical_groups.is_empty() {
        let any_cjk = vertical_groups.iter().any(|g| text::contains_cjk(&g.text));
        vertical_groups.sort_by(|a, b| {
            let overlap = (a.bounds.bottom().min(b.bounds.bottom()) - a.bounds.top().max(b.bounds.top())).max(0);
            let min_h = a.bounds.height.min(b.bounds.height).max(1);
            if overlap * 100 >= min_h * 35 {
                if any_cjk {
                    b.bounds.right().cmp(&a.bounds.right())
                } else {
                    a.bounds.left().cmp(&b.bounds.left())
                }
            } else {
                a.bounds.top().cmp(&b.bounds.top())
            }
        });
        result.extend(vertical_groups);
    }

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

// A lone digit on the next line can identify the boundaries of a desktop
// caption even when the gaps to its neighbors look like word spaces.
fn label_span(
    row: &[usize],
    next: Option<&[usize]>,
    hits: &[OcrHit],
    wrapped: bool,
) -> Option<(usize, usize)> {
    let below = next?;
    if row.len() < 3 || below.len() != 1 {
        return None;
    }
    let digit = &hits[below[0]].word;
    if digit.text.len() != 1 || !digit.text.as_bytes()[0].is_ascii_digit() {
        return None;
    }
    let d = word_box(digit);
    if d.height < 6 || d.width > d.height * 3 / 2 {
        return None;
    }
    let at = |j: usize| word_box(&hits[row[j]].word);
    // Preserve an already centered run. A middle pair can be even closer
    // to the digit by chance when a full caption is the right answer.
    let mut run = at(0);
    let mut centered = false;
    for k in 1..=row.len() {
        let b = at(k.min(row.len() - 1));
        if k == row.len()
            || b.left() - run.right()
                > if wrapped {
                    (b.height.min(run.height) * 11 / 20).max(6)
                } else {
                    ((b.height.min(run.height) * 3 + 2) / 4).max(12)
                }
        {
            if run.height <= d.height * 3
                && link_score(run, d) > 0.0
                && (run.left() + run.right() - d.left() - d.right()).abs() <= run.height * 3 / 2
            {
                centered = true;
            }
            run = b;
        } else {
            run = run.union(b);
        }
    }
    let mut best = None;
    let mut score = i32::MAX;
    for i in 0..row.len() {
        let first = at(i);
        if first.left() > d.right() {
            break;
        }
        if first.height > d.height * 3 || first.height * 3 < d.height * 2 {
            continue;
        }
        let mut rect = first;
        let mut inner = 0;
        for j in i..(i + 5).min(row.len()) {
            let b = at(j);
            if b.height > first.height * 2 || 2 * b.height < first.height || !same_row(first, b) {
                break;
            }
            if j > i {
                inner = inner.max(b.left() - rect.right());
                if inner * 2 > first.height {
                    break;
                }
                rect = rect.union(b);
            }
            let h = rect.height;
            let error = (rect.left() + rect.right() - d.left() - d.right()).abs();
            if rect.width < h * 2
                || rect.width > h * 9
                || error * 2 > h
                || link_score(rect, d) <= 0.0
            {
                continue;
            }
            let boundary =
                |side: RectI, gap: i32| side.height > h * 3 || gap * 4 >= h && gap >= inner;
            if i > 0 && !boundary(at(i - 1), rect.left() - at(i - 1).right()) {
                continue;
            }
            if j + 1 < row.len() && !boundary(at(j + 1), at(j + 1).left() - rect.right()) {
                continue;
            }
            if centered {
                if i == 0 || j + 1 == row.len() {
                    continue;
                }
                let edge = (rect.left() - at(i - 1).right()).min(at(j + 1).left() - rect.right());
                if edge * 5 < h * 2 || edge * 2 < inner * 3 {
                    continue;
                }
            }
            if error < score {
                best = Some((i, j + 1));
                score = error;
            }
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{OcrDocument, OcrLine, PixelBounds};
    use crate::selection::flatten;

    fn mk_word(text: &str, x: f64, y: f64, w: f64, h: f64) -> OcrWord {
        OcrWord {
            text: text.into(),
            bounds: PixelBounds::new(x, y, w, h),
            space_before: None,
            characters: None,
        }
    }

    #[test]
    fn wrapped_digit_does_not_join_neighboring_icon_labels() {
        let mut doc = OcrDocument {
            text: String::new(),
            lines: vec![
                OcrLine {
                    text: String::new(),
                    bounds: PixelBounds::new(45., 126., 303., 28.),
                    words: vec![
                        mk_word("Riot", 45., 127., 35., 26.),
                        mk_word("Client", 85., 128., 43., 26.),
                        mk_word("Slime", 145., 126., 41., 28.),
                        mk_word("Rancher", 196., 126., 60., 28.),
                        mk_word("AI", 284., 126., 18., 28.),
                        mk_word("Tools", 307., 126., 41., 28.),
                    ],
                },
                OcrLine {
                    text: "2".into(),
                    bounds: PixelBounds::new(191., 155., 14., 18.),
                    words: vec![mk_word("2", 191., 155., 14., 18.)],
                },
            ],
        };
        let groups = build_text_groups(&flatten(&doc));
        assert!(groups.iter().any(|g| g.text == "Slime Rancher 2"));
        assert!(groups.iter().any(|g| g.text == "Riot Client"));
        assert!(groups.iter().any(|g| g.text == "AI Tools"));
        doc.lines.pop();
        assert_eq!(build_text_groups(&flatten(&doc)).len(), 2);
    }



    #[test]
    fn single_digit_centers_a_title_between_close_neighbors() {
        let doc = OcrDocument {
            text: String::new(),
            lines: vec![
                OcrLine {
                    text: String::new(),
                    bounds: PixelBounds::new(0., 0., 192., 20.),
                    words: vec![
                        mk_word("One", 0., 0., 32., 20.),
                        mk_word("Middle", 42., 0., 52., 20.),
                        mk_word("Title", 98., 0., 42., 20.),
                        mk_word("Next", 150., 0., 42., 20.),
                    ],
                },
                OcrLine {
                    text: "2".into(),
                    bounds: PixelBounds::new(85., 23., 12., 20.),
                    words: vec![mk_word("2", 85., 23., 12., 20.)],
                },
            ],
        };
        let groups = build_text_groups(&flatten(&doc));
        assert!(groups.iter().any(|g| g.text == "Middle Title 2"), "{groups:?}");
    }

    #[test]
    fn groups_rtl_arabic_and_bidi_in_logical_order() {
        // Visual screen layout left-to-right: "العالم"(10) "2026"(90) "مرحبا"(150)
        let doc = OcrDocument {
            text: String::new(),
            lines: vec![OcrLine {
                text: String::new(),
                bounds: PixelBounds::new(10.0, 20.0, 200.0, 22.0),
                words: vec![
                    mk_word("العالم", 10.0, 20.0, 60.0, 22.0),
                    mk_word("2026", 80.0, 20.0, 50.0, 22.0),
                    mk_word("مرحبا", 140.0, 20.0, 65.0, 22.0),
                ],
            }],
        };
        let hits = flatten(&doc);
        let groups = build_text_groups(&hits);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].text, "مرحبا 2026 العالم");
    }

    #[test]
    fn groups_vertical_cjk_columns_right_to_left_without_scrambling() {
        // Two side-by-side vertical Japanese columns:
        // Left column (second in reading order): 世(100,10) 界(100,36) へ(100,62)
        // Right column (first in reading order): こ(150,10) ん(150,36) に(150,62)
        let doc = OcrDocument {
            text: String::new(),
            lines: vec![
                OcrLine {
                    text: "世界へ".into(),
                    bounds: PixelBounds::new(100.0, 10.0, 22.0, 74.0),
                    words: vec![
                        mk_word("世", 100.0, 10.0, 22.0, 22.0),
                        mk_word("界", 100.0, 36.0, 22.0, 22.0),
                        mk_word("へ", 100.0, 62.0, 22.0, 22.0),
                    ],
                },
                OcrLine {
                    text: "こんに".into(),
                    bounds: PixelBounds::new(150.0, 10.0, 22.0, 74.0),
                    words: vec![
                        mk_word("こ", 150.0, 10.0, 22.0, 22.0),
                        mk_word("ん", 150.0, 36.0, 22.0, 22.0),
                        mk_word("に", 150.0, 62.0, 22.0, 22.0),
                    ],
                },
            ],
        };
        let hits = flatten(&doc);
        let groups = build_text_groups(&hits);
        assert_eq!(groups.len(), 2);
        // Right column comes first for vertical CJK
        assert_eq!(groups[0].text, "こんに");
        assert_eq!(groups[1].text, "世界へ");
    }

    #[test]
    fn preserves_ltr_wrapped_desktop_icon_labels() {
        let doc = OcrDocument {
            text: String::new(),
            lines: vec![
                OcrLine {
                    text: "Bambu Slime Rancher".into(),
                    bounds: PixelBounds::new(145.0, 130.0, 197.0, 20.0),
                    words: vec![
                        mk_word("Bambu", 145.0, 130.0, 58.0, 20.0),
                        mk_word("Slime", 232.0, 130.0, 45.0, 20.0),
                        mk_word("Rancher", 282.0, 130.0, 60.0, 20.0),
                    ],
                },
                OcrLine {
                    text: "Studio 2".into(),
                    bounds: PixelBounds::new(146.0, 157.0, 147.0, 20.0),
                    words: vec![
                        mk_word("Studio", 146.0, 157.0, 57.0, 20.0),
                        mk_word("2", 281.0, 157.0, 12.0, 20.0),
                    ],
                },
            ],
        };
        let hits = flatten(&doc);
        let groups = build_text_groups(&hits);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].text, "Bambu Studio");
        assert_eq!(groups[1].text, "Slime Rancher 2");
    }
}
