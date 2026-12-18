use std::collections::{BTreeMap, HashMap, HashSet};

use crate::layout::TextGroup;
use crate::models::{OcrDocument, OcrLine, OcrWord, PixelBounds, PointI, RectI};
use crate::text;

#[derive(Debug, Clone)]
pub struct OcrHit {
    pub word: OcrWord,
    pub line_index: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OcrTextPosition {
    pub word_index: usize,
    pub character_index: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OcrTextRange {
    pub first: OcrTextPosition,
    pub last: OcrTextPosition,
}

impl OcrTextRange {
    pub fn between(a: OcrTextPosition, b: OcrTextPosition) -> Self {
        if a.word_index < b.word_index
            || (a.word_index == b.word_index && a.character_index <= b.character_index)
        {
            Self { first: a, last: b }
        } else {
            Self { first: b, last: a }
        }
    }
}

pub struct OcrHitIndex {
    cells: HashMap<(i32, i32), Vec<usize>>,
}

impl OcrHitIndex {
    const CELL_SIZE: f64 = 96.0;
    const MAX_PADDING: f64 = 30.0;

    pub fn new(hits: &[OcrHit]) -> Self {
        let mut cells: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
        for (i, hit) in hits.iter().enumerate() {
            let b = hit.word.bounds;
            let left = Self::cell(b.x - Self::MAX_PADDING);
            let right = Self::cell(b.x + b.width + Self::MAX_PADDING);
            let top = Self::cell(b.y - 3.0);
            let bottom = Self::cell(b.y + b.height + 3.0);
            for y in top..=bottom {
                for x in left..=right {
                    cells.entry((x, y)).or_default().push(i);
                }
            }
        }
        Self { cells }
    }

    pub fn word_at(&self, hits: &[OcrHit], point: PointI, extend_horizontally: bool) -> Option<usize> {
        let key = (Self::cell(point.x as f64), Self::cell(point.y as f64));
        let candidates = self.cells.get(&key)?;
        word_at_candidates(hits, point, extend_horizontally, Some(candidates))
    }

    fn cell(coord: f64) -> i32 {
        (coord / Self::CELL_SIZE).floor() as i32
    }
}

pub fn flatten(doc: &OcrDocument) -> Vec<OcrHit> {
    let mut hits = Vec::new();
    for (line_index, line) in doc.lines.iter().enumerate() {
        for word in &line.words {
            hits.push(OcrHit {
                word: word.clone(),
                line_index,
            });
        }
    }
    hits
}

pub fn word_at_candidates(
    hits: &[OcrHit],
    point: PointI,
    extend_horizontally: bool,
    candidates: Option<&[usize]>,
) -> Option<usize> {
    let mut best: Option<usize> = None;
    let mut best_dist = f64::MAX;
    let mut best_center_dist = f64::MAX;
    let px = point.x as f64;
    let py = point.y as f64;

    let count = candidates.map_or(hits.len(), |c| c.len());
    for idx in 0..count {
        let i = candidates.map_or(idx, |c| c[idx]);
        let b = hits[i].word.bounds;
        let dx = (b.x - px).max(px - b.x - b.width).max(0.0);
        let dy = (b.y - py).max(py - b.y - b.height).max(0.0);
        let h_pad = if extend_horizontally {
            (b.height * 0.75).clamp(8.0, 30.0)
        } else {
            3.0
        };
        if dx > h_pad || dy > 3.0 {
            continue;
        }
        let dist = dx * dx + dy * dy;
        let cx = px - (b.x + b.width / 2.0);
        let cy = py - (b.y + b.height / 2.0);
        let center_dist = cx * cx + cy * cy;
        if dist > best_dist || (dist == best_dist && center_dist >= best_center_dist) {
            continue;
        }
        best = Some(i);
        best_dist = dist;
        best_center_dist = center_dist;
    }
    best
}

pub fn position_at(hits: &[OcrHit], word_index: usize, point: PointI) -> OcrTextPosition {
    let word = &hits[word_index].word;
    let Some(chars) = word.characters.as_deref().filter(|c| !c.is_empty()) else {
        return OcrTextPosition {
            word_index,
            character_index: 0,
        };
    };
    let px = point.x as f64;
    let py = point.y as f64;
    let mut best_i = 0;
    let mut best_d = f64::MAX;
    for (i, ch) in chars.iter().enumerate() {
        let dx = px - (ch.bounds.x + ch.bounds.width / 2.0);
        let dy = py - (ch.bounds.y + ch.bounds.height / 2.0);
        let d = dx * dx + dy * dy;
        if d < best_d {
            best_d = d;
            best_i = i;
        }
    }
    OcrTextPosition {
        word_index,
        character_index: best_i,
    }
}

pub fn character_count(word: &OcrWord) -> usize {
    word.characters
        .as_deref()
        .filter(|c| !c.is_empty())
        .map_or(1, |c| c.len())
}

pub fn move_character(hits: &[OcrHit], pos: OcrTextPosition, step: i32) -> OcrTextPosition {
    let mut wi = pos.word_index;
    let mut ci = pos.character_index;
    if step < 0 {
        if ci > 0 {
            ci -= 1;
        } else if wi > 0 {
            wi -= 1;
            ci = character_count(&hits[wi].word) - 1;
        }
    } else if ci + 1 < character_count(&hits[wi].word) {
        ci += 1;
    } else if wi + 1 < hits.len() {
        wi += 1;
        ci = 0;
    }
    OcrTextPosition {
        word_index: wi,
        character_index: ci,
    }
}

pub fn selected_bounds(word: &OcrWord, first: usize, last: usize) -> PixelBounds {
    let Some(chars) = word.characters.as_deref().filter(|c| !c.is_empty()) else {
        return word.bounds;
    };
    if first == 0 && last + 1 >= chars.len() {
        return word.bounds;
    }
    let mut left = f64::INFINITY;
    let mut top = f64::INFINITY;
    let mut right = f64::NEG_INFINITY;
    let mut bottom = f64::NEG_INFINITY;
    for ch in &chars[first..=last.min(chars.len() - 1)] {
        left = left.min(ch.bounds.x);
        top = top.min(ch.bounds.y);
        right = right.max(ch.bounds.right());
        bottom = bottom.max(ch.bounds.bottom());
    }
    PixelBounds::new(left, top, right - left, bottom - top)
}

pub fn character_indices(range: OcrTextRange, word_index: usize, word: &OcrWord) -> (usize, usize) {
    let first = if word_index == range.first.word_index {
        range.first.character_index
    } else {
        0
    };
    let last = if word_index == range.last.word_index {
        range.last.character_index
    } else {
        character_count(word) - 1
    };
    (first, last)
}

pub fn slice_range(hits: &[OcrHit], range: OcrTextRange) -> Vec<OcrWord> {
    let mut out = Vec::with_capacity(range.last.word_index - range.first.word_index + 1);
    for i in range.first.word_index..=range.last.word_index {
        let word = &hits[i].word;
        let (first, last) = character_indices(range, i, word);
        let Some(chars) = word.characters.as_deref().filter(|c| !c.is_empty()) else {
            out.push(word.clone());
            continue;
        };
        if first == 0 && last + 1 >= chars.len() {
            out.push(word.clone());
            continue;
        }
        let end = last.min(chars.len() - 1);
        let text: String = chars[first..=end].iter().map(|c| c.text.as_str()).collect();
        out.push(OcrWord {
            text,
            bounds: selected_bounds(word, first, end),
            space_before: word.space_before,
            characters: None,
        });
    }
    out
}

pub fn text_for_range(hits: &[OcrHit], range: OcrTextRange, words: &[OcrWord]) -> String {
    let mut by_line: BTreeMap<usize, Vec<&OcrWord>> = BTreeMap::new();
    for (offset, word) in words.iter().enumerate() {
        let line = hits[range.first.word_index + offset].line_index;
        by_line.entry(line).or_default().push(word);
    }
    by_line
        .values()
        .map(|ws| text::join_words(ws.iter().copied()))
        .collect::<Vec<_>>()
        .join("\r\n")
}

pub fn text_between(hits: &[OcrHit], first: usize, last: usize) -> String {
    if hits.is_empty() {
        return String::new();
    }
    let a = first.min(hits.len() - 1);
    let b = last.min(hits.len() - 1);
    let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
    let mut by_line: BTreeMap<usize, Vec<&OcrWord>> = BTreeMap::new();
    for hit in &hits[lo..=hi] {
        by_line.entry(hit.line_index).or_default().push(&hit.word);
    }
    by_line
        .values()
        .map(|ws| text::join_words(ws.iter().copied()))
        .collect::<Vec<_>>()
        .join("\r\n")
}

pub fn words_inside(hits: &[OcrHit], area: RectI) -> Vec<usize> {
    (0..hits.len())
        .filter(|&i| {
            let b = hits[i].word.bounds;
            let cx = (b.x + b.width / 2.0).round() as i32;
            let cy = (b.y + b.height / 2.0).round() as i32;
            area.contains_pt(cx, cy)
        })
        .collect()
}

pub fn text_for_indices(hits: &[OcrHit], indices: &[usize]) -> String {
    let mut sorted = indices.to_vec();
    sorted.sort_unstable();
    let mut by_line: BTreeMap<usize, Vec<&OcrWord>> = BTreeMap::new();
    for i in sorted {
        let hit = &hits[i];
        by_line.entry(hit.line_index).or_default().push(&hit.word);
    }
    by_line
        .values()
        .map(|ws| text::join_words(ws.iter().copied()))
        .collect::<Vec<_>>()
        .join("\r\n")
}

pub fn word_bounds<'a>(words: impl IntoIterator<Item = &'a OcrWord>, image_size: (i32, i32)) -> RectI {
    let mut left = f64::INFINITY;
    let mut top = f64::INFINITY;
    let mut right = f64::NEG_INFINITY;
    let mut bottom = f64::NEG_INFINITY;
    let mut any = false;
    for w in words {
        any = true;
        left = left.min(w.bounds.x);
        top = top.min(w.bounds.y);
        right = right.max(w.bounds.right());
        bottom = bottom.max(w.bounds.bottom());
    }
    if !any {
        return RectI::default();
    }
    let rect = RectI::from_ltrb(
        left.floor() as i32 - 4,
        top.floor() as i32 - 4,
        right.ceil() as i32 + 4,
        bottom.ceil() as i32 + 4,
    );
    rect.intersect(RectI::new(0, 0, image_size.0, image_size.1))
}

pub fn tap_range(
    hits: &[OcrHit],
    group: &TextGroup,
    word_index: Option<usize>,
    precise_mode: bool,
) -> Option<(usize, usize)> {
    let wi = word_index?;
    if precise_mode || text::contains_cjk(&hits[wi].word.text) {
        return Some((wi, wi));
    }
    if !text::contains_cjk(&group.text) {
        return if is_compact_wrapped_label(hits, group) {
            None
        } else {
            Some((wi, wi))
        };
    }
    if !is_latin_char(&hits[wi], &hits[wi]) {
        return Some((wi, wi));
    }
    let mut first = wi;
    let mut last = wi;
    while first > 0
        && hits[first].word.space_before == Some(false)
        && is_latin_char(&hits[first - 1], &hits[wi])
    {
        first -= 1;
    }
    while last + 1 < hits.len()
        && hits[last + 1].word.space_before == Some(false)
        && is_latin_char(&hits[last + 1], &hits[wi])
    {
        last += 1;
    }
    Some((first, last))
}

fn is_compact_wrapped_label(hits: &[OcrHit], group: &TextGroup) -> bool {
    if !(2..=4).contains(&group.word_indices.len()) {
        return false;
    }
    let distinct_lines: HashSet<usize> = group.word_indices.iter().map(|&i| hits[i].line_index).collect();
    matches!(distinct_lines.len(), 2 | 3) && group.bounds.width <= 150 && group.bounds.height <= 100
}

fn is_latin_char(candidate: &OcrHit, origin: &OcrHit) -> bool {
    if candidate.line_index != origin.line_index {
        return false;
    }
    let mut chars = candidate.word.text.chars();
    let Some(c) = chars.next() else {
        return false;
    };
    chars.next().is_none() && c.is_alphanumeric() && !text::is_cjk(c)
}

pub struct OcrDocumentBuilder {
    lines: Vec<OcrLine>,
    words: Vec<OcrWord>,
}

impl OcrDocumentBuilder {
    pub fn new(baseline: &OcrDocument) -> Self {
        let lines = baseline.lines.clone();
        let words = baseline.lines.iter().flat_map(|l| l.words.iter().cloned()).collect();
        Self { lines, words }
    }

    pub fn add(&mut self, result: &OcrDocument, area: RectI) {
        let dx = area.x as f64;
        let dy = area.y as f64;
        for line in &result.lines {
            let mut accepted = Vec::new();
            for word in &line.words {
                if word.text.trim().is_empty() || word.bounds.width <= 0.0 || word.bounds.height <= 0.0 {
                    continue;
                }
                let projected = OcrWord {
                    text: word.text.clone(),
                    bounds: word.bounds.offset(dx, dy),
                    space_before: word.space_before,
                    characters: word.characters.as_ref().map(|cs| {
                        cs.iter()
                            .map(|c| crate::models::OcrCharacter {
                                text: c.text.clone(),
                                bounds: c.bounds.offset(dx, dy),
                            })
                            .collect()
                    }),
                };
                if self.words.iter().any(|e| same_location(e.bounds, projected.bounds))
                    || self.covered_by_existing(projected.bounds)
                {
                    continue;
                }
                accepted.push(projected.clone());
                self.words.push(projected);
            }
            if accepted.is_empty() {
                continue;
            }
            let left = accepted.iter().map(|w| w.bounds.x).fold(f64::INFINITY, f64::min);
            let top = accepted.iter().map(|w| w.bounds.y).fold(f64::INFINITY, f64::min);
            let right = accepted.iter().map(|w| w.bounds.right()).fold(f64::NEG_INFINITY, f64::max);
            let bottom = accepted.iter().map(|w| w.bounds.bottom()).fold(f64::NEG_INFINITY, f64::max);
            let text = text::join_words(accepted.iter());
            self.lines.push(OcrLine {
                text,
                bounds: PixelBounds::new(left, top, right - left, bottom - top),
                words: accepted,
            });
        }
    }

    pub fn build(self) -> OcrDocument {
        let text = self
            .lines
            .iter()
            .map(|l| l.text.as_str())
            .collect::<Vec<_>>()
            .join("\r\n");
        OcrDocument { text, lines: self.lines }
    }

    fn covered_by_existing(&self, candidate: PixelBounds) -> bool {
        let area = candidate.width * candidate.height;
        if area <= 0.0 {
            return false;
        }
        let mut covered = 0.0;
        for w in &self.words {
            let b = w.bounds;
            let ow = (b.right().min(candidate.right()) - b.x.max(candidate.x)).max(0.0);
            let oh = (b.bottom().min(candidate.bottom()) - b.y.max(candidate.y)).max(0.0);
            covered += ow * oh;
            if covered >= area * 0.65 {
                return true;
            }
        }
        false
    }
}

fn same_location(a: PixelBounds, b: PixelBounds) -> bool {
    let ow = (a.right().min(b.right()) - a.x.max(b.x)).max(0.0);
    let oh = (a.bottom().min(b.bottom()) - a.y.max(b.y)).max(0.0);
    let smaller = (a.width * a.height).min(b.width * b.height);
    smaller > 0.0 && (ow * oh) / smaller >= 0.55
}
