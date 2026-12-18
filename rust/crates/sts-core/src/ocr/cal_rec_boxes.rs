use crate::models::PointI;
use crate::ocr::geometry::PointF;
use crate::ocr::preprocess::CropContext;

#[derive(Debug, Clone)]
pub struct TextLine {
    pub chars: Vec<String>,
    pub char_scores: Vec<f32>,
    pub char_cols: Vec<i32>,
    pub col_count: i32,
    pub line_txt_len: f32,
}

#[derive(Debug, Clone)]
pub struct WordBox {
    pub text: String,
    pub score: f32,
    pub box_points: [PointI; 4],
    pub characters: Option<Vec<WordBox>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WordType {
    Cn,
    EnNum,
}

struct Cell {
    text: String,
    score: f32,
    points: [PointF; 4],
    characters: Option<Vec<Cell>>,
}

pub fn build_word_boxes(
    line: &TextLine,
    crop: &CropContext,
    return_single_char_box: bool,
    return_word_characters: bool,
) -> Option<Vec<WordBox>> {
    if line.chars.is_empty() || line.col_count <= 0 {
        return None;
    }
    let line_text: String = line.chars.iter().map(String::as_str).collect();
    if line_text.is_empty() {
        return None;
    }

    let split_label_values = !return_single_char_box && !has_chinese_char(&line_text);
    let (words, word_cols, word_scores, word_types, line_txt_len) =
        build_word_info(line, split_label_values);
    if words.is_empty() {
        return None;
    }

    let rec_w = if crop.rotated_90 {
        crop.part_img_height
    } else {
        crop.part_img_width
    } as f32;
    let rec_h = if crop.rotated_90 {
        crop.part_img_width
    } else {
        crop.part_img_height
    } as f32;

    let avg_col_width = rec_w / line_txt_len;
    let is_all_en_num = word_types.iter().all(|&t| t == WordType::EnNum);
    let per_word = is_all_en_num && !return_single_char_box;

    let mut char_widths = Vec::new();
    for cols in &word_cols {
        if cols.len() > 1 {
            let total = (cols[cols.len() - 1] - cols[0]) as f32 * avg_col_width;
            char_widths.push(total / (cols.len() - 1) as f32);
        }
    }
    let avg_char_width = if !char_widths.is_empty() {
        char_widths.iter().sum::<f32>() / char_widths.len() as f32
    } else {
        let len = line_text.chars().count();
        if len > 0 { rec_w / len as f32 } else { avg_col_width }
    };

    let mut cells: Vec<Cell> = Vec::new();
    for w_idx in 0..words.len() {
        let word = &words[w_idx];
        let cols = &word_cols[w_idx];
        let scores = &word_scores[w_idx];
        let per_char = build_cells_for_word(cols, avg_char_width, avg_col_width, rec_w, rec_h);
        if per_char.is_empty() {
            continue;
        }
        if per_word {
            let mut xmin = f32::MAX;
            let mut ymin = f32::MAX;
            let mut xmax = f32::MIN;
            let mut ymax = f32::MIN;
            for c in &per_char {
                for &p in c {
                    xmin = xmin.min(p.x);
                    ymin = ymin.min(p.y);
                    xmax = xmax.max(p.x);
                    ymax = ymax.max(p.y);
                }
            }
            let word_cell = [
                PointF::new(xmin, ymin),
                PointF::new(xmax, ymin),
                PointF::new(xmax, ymax),
                PointF::new(xmin, ymax),
            ];
            let word_text: String = word.iter().map(String::as_str).collect();
            let avg_score = scores.iter().sum::<f32>() / scores.len() as f32;
            let characters = if return_word_characters && word.len() > 1 {
                let mut chs: Vec<Cell> = (0..word.len())
                    .map(|c| Cell {
                        text: word[c].clone(),
                        score: scores[c],
                        points: per_char[c],
                        characters: None,
                    })
                    .collect();
                adjust_box_overlap(&mut chs);
                Some(chs)
            } else {
                None
            };
            cells.push(Cell {
                text: word_text,
                score: avg_score,
                points: word_cell,
                characters,
            });
        } else {
            for c in 0..per_char.len().min(word.len()) {
                cells.push(Cell {
                    text: word[c].clone(),
                    score: scores[c],
                    points: per_char[c],
                    characters: None,
                });
            }
        }
    }

    if cells.is_empty() {
        return None;
    }

    cells.sort_by(|a, b| a.points[0].x.total_cmp(&b.points[0].x));
    adjust_box_overlap(&mut cells);

    let out = cells
        .iter()
        .map(|cell| map_cell(cell, crop, rec_w))
        .collect();
    Some(out)
}

fn map_cell(cell: &Cell, crop: &CropContext, rec_w: f32) -> WordBox {
    let mapped = order_points(reverse_map(&cell.points, crop, rec_w));
    let pts = [
        PointI::new(mapped[0].x.round() as i32, mapped[0].y.round() as i32),
        PointI::new(mapped[1].x.round() as i32, mapped[1].y.round() as i32),
        PointI::new(mapped[2].x.round() as i32, mapped[2].y.round() as i32),
        PointI::new(mapped[3].x.round() as i32, mapped[3].y.round() as i32),
    ];
    let characters = cell
        .characters
        .as_ref()
        .map(|children| children.iter().map(|c| map_cell(c, crop, rec_w)).collect());
    WordBox {
        text: cell.text.clone(),
        score: cell.score,
        box_points: pts,
        characters,
    }
}

fn build_cells_for_word(
    word_cols: &[i32],
    avg_char_width: f32,
    avg_col_width: f32,
    rec_w: f32,
    rec_h: f32,
) -> Vec<[PointF; 4]> {
    let mut cells = Vec::with_capacity(word_cols.len());
    for &col_idx in word_cols {
        let cx = (col_idx as f32 + 0.5) * avg_col_width;
        let x0 = (cx - avg_char_width * 0.5).max(0.0);
        let mut x1 = (cx + avg_char_width * 0.5).min(rec_w);
        if x1 <= x0 {
            x1 = (x0 + 1.0).min(rec_w);
        }
        cells.push([
            PointF::new(x0, 0.0),
            PointF::new(x1, 0.0),
            PointF::new(x1, rec_h),
            PointF::new(x0, rec_h),
        ]);
    }
    cells.sort_by(|a, b| a[0].x.total_cmp(&b[0].x));
    cells
}

fn adjust_box_overlap(cells: &mut [Cell]) {
    for i in 0..cells.len().saturating_sub(1) {
        let cur_right = cells[i].points[1].x;
        let nxt_left = cells[i + 1].points[0].x;
        if cur_right > nxt_left {
            let dist = (cur_right - nxt_left).abs();
            let half = dist * 0.5;
            cells[i].points[1].x -= half;
            cells[i].points[2].x -= half;
            cells[i + 1].points[0].x += dist - half;
            cells[i + 1].points[3].x += dist - half;
        }
    }
}

fn reverse_map(cell: &[PointF; 4], crop: &CropContext, rec_w: f32) -> [PointF; 4] {
    let mut out = [PointF::default(); 4];
    for i in 0..4 {
        let rx = cell[i].x;
        let ry = cell[i].y;
        let (px, py) = if crop.rotated_90 {
            (ry, rec_w - rx)
        } else {
            (rx, ry)
        };
        let (cx, cy) = if crop.has_perspective {
            crop.inv_perspective.map_point(px, py)
        } else {
            (px, py)
        };
        out[i] = PointF::new(cx + crop.left as f32, cy + crop.top as f32);
    }
    out
}

fn order_points(pts: [PointF; 4]) -> [PointF; 4] {
    let mut tl = 0;
    let mut tr = 0;
    let mut br = 0;
    let mut bl = 0;
    let mut min_sum = f32::MAX;
    let mut max_sum = f32::MIN;
    let mut min_diff = f32::MAX;
    let mut max_diff = f32::MIN;
    for (i, &p) in pts.iter().enumerate() {
        let s = p.x + p.y;
        let d = p.y - p.x;
        if s < min_sum { min_sum = s; tl = i; }
        if s > max_sum { max_sum = s; br = i; }
        if d < min_diff { min_diff = d; tr = i; }
        if d > max_diff { max_diff = d; bl = i; }
    }
    [pts[tl], pts[tr], pts[br], pts[bl]]
}

fn build_word_info(
    line: &TextLine,
    split_label_values: bool,
) -> (Vec<Vec<String>>, Vec<Vec<i32>>, Vec<Vec<f32>>, Vec<WordType>, f32) {
    let line_txt_len = if line.line_txt_len > 0.0 {
        line.line_txt_len
    } else {
        line.col_count as f32
    };
    let mut words = Vec::new();
    let mut word_cols = Vec::new();
    let mut word_scores = Vec::new();
    let mut word_types = Vec::new();

    if line.chars.is_empty() {
        return (words, word_cols, word_scores, word_types, line_txt_len);
    }

    let first_cap = if has_chinese_char(&line.chars[0]) { 3 } else { 2 };
    let first_col_width = first_cap.min(line.char_cols[0]);

    let mut cur_word: Vec<String> = Vec::new();
    let mut cur_cols: Vec<i32> = Vec::new();
    let mut cur_scores: Vec<f32> = Vec::new();
    let mut state: Option<WordType> = None;

    for i in 0..line.chars.len() {
        let ch = &line.chars[i];
        if ch.is_empty() || (ch.chars().count() == 1 && ch.chars().next().is_some_and(char::is_whitespace)) {
            if !cur_word.is_empty() {
                words.push(std::mem::take(&mut cur_word));
                word_cols.push(std::mem::take(&mut cur_cols));
                word_scores.push(std::mem::take(&mut cur_scores));
                word_types.push(state.unwrap_or(WordType::EnNum));
            }
            continue;
        }
        let c_state = if has_chinese_char(ch) { WordType::Cn } else { WordType::EnNum };
        if state.is_none() {
            state = Some(c_state);
        }
        let col_width = if i == 0 {
            first_col_width
        } else {
            line.char_cols[i] - line.char_cols[i - 1]
        };
        if state != Some(c_state)
            || col_width > 5
            || (split_label_values && starts_label_value(&cur_word, ch))
        {
            if !cur_word.is_empty() {
                words.push(std::mem::take(&mut cur_word));
                word_cols.push(std::mem::take(&mut cur_cols));
                word_scores.push(std::mem::take(&mut cur_scores));
                word_types.push(state.unwrap_or(WordType::EnNum));
            }
            state = Some(c_state);
        }
        cur_word.push(ch.clone());
        cur_cols.push(line.char_cols[i]);
        cur_scores.push(line.char_scores[i]);
    }
    if !cur_word.is_empty() {
        words.push(cur_word);
        word_cols.push(cur_cols);
        word_scores.push(cur_scores);
        word_types.push(state.unwrap_or(WordType::EnNum));
    }
    (words, word_cols, word_scores, word_types, line_txt_len)
}

fn starts_label_value(word: &[String], next: &str) -> bool {
    if word.len() < 2 {
        return false;
    }
    if !matches!(word[word.len() - 1].as_str(), ":" | "=") {
        return false;
    }
    let Some(first_next) = next.chars().next() else {
        return false;
    };
    if !first_next.is_alphanumeric() {
        return false;
    }
    let mut has_letter = false;
    for s in &word[..word.len() - 1] {
        for c in s.chars() {
            if c.is_alphabetic() {
                has_letter = true;
            } else if !c.is_alphanumeric() && !matches!(c, '-' | '_') {
                return false;
            }
        }
    }
    has_letter
}

fn has_chinese_char(s: &str) -> bool {
    s.chars().any(|c| {
        matches!(c, '\u{4E00}'..='\u{9FFF}' | '\u{3000}'..='\u{303F}' | '\u{FF00}'..='\u{FFEF}')
    })
}
