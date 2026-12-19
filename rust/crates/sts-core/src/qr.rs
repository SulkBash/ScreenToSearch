use std::collections::HashSet;

use rayon::prelude::*;
use rxing::common::HybridBinarizer;
use rxing::multi::{GenericMultipleBarcodeReader, MultipleBarcodeReader};
use rxing::qrcode::QRCodeReader;
use rxing::{BarcodeFormat, BinaryBitmap, DecodeHints, Luma8LuminanceSource};

use crate::models::{QrCodeTarget, RawBgraImage, RectI};

pub fn find_qr_codes_encoded(bytes: &[u8]) -> Result<Vec<QrCodeTarget>, String> {
    let img = RawBgraImage::from_encoded(bytes)?;
    Ok(find_qr_codes_bgra(&img.data, img.width, img.height, img.stride))
}

pub fn find_qr_codes_bgra(bgra: &[u8], width: u32, height: u32, stride: usize) -> Vec<QrCodeTarget> {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 {
        return Vec::new();
    }

    let mut luma = vec![0u8; w * h];
    for y in 0..h {
        let src = &bgra[y * stride..y * stride + w * 4];
        let dst = &mut luma[y * w..(y + 1) * w];
        for x in 0..w {
            let px = x * 4;
            let b = src[px] as u32;
            let g = src[px + 1] as u32;
            let r = src[px + 2] as u32;
            dst[x] = ((29 * b + 150 * g + 77 * r) >> 8) as u8;
        }
    }

    let frame = RectI::new(0, 0, width as i32, height as i32);
    let mut targets: Vec<QrCodeTarget> = Vec::new();

    // Pass 1: native resolution (normal + inverted)
    scan_luma(&luma, width, height, 1.0, 0, 0, frame, &mut targets, false);
    scan_luma(&luma, width, height, 1.0, 0, 0, frame, &mut targets, true);

    // Pass 2: 2x upscaled luma for small/dense QR codes.
    // On standard monitors (<= 2600x1600), upscale the full frame; on 4K / 5K / ultrawide displays,
    // scan overlapping 2x tiles in parallel so small QR codes are detected everywhere with bounded memory.
    if width <= 2600 && height <= 1600 {
        let (up, w2, h2) = upscale_luma_2x(&luma, w, h, 0, 0, w, h);
        scan_luma(&up, w2, h2, 0.5, 0, 0, frame, &mut targets, false);
        scan_luma(&up, w2, h2, 0.5, 0, 0, frame, &mut targets, true);
    } else {
        const TILE_W: usize = 1600;
        const TILE_H: usize = 1200;
        const OVERLAP: usize = 240;
        let step_x = TILE_W - OVERLAP;
        let step_y = TILE_H - OVERLAP;
        let mut tiles: Vec<(usize, usize, usize, usize)> = Vec::new();
        let mut ty = 0usize;
        loop {
            let th = TILE_H.min(h - ty);
            let mut tx = 0usize;
            loop {
                let tw = TILE_W.min(w - tx);
                tiles.push((tx, ty, tw, th));
                if tx + tw >= w {
                    break;
                }
                tx = (tx + step_x).min(w - TILE_W.min(w));
            }
            if ty + th >= h {
                break;
            }
            ty = (ty + step_y).min(h - TILE_H.min(h));
        }

        let tile_targets: Vec<Vec<QrCodeTarget>> = tiles
            .into_par_iter()
            .map(|(tx, ty, tw, th)| {
                let (up, w2, h2) = upscale_luma_2x(&luma, w, h, tx, ty, tw, th);
                let mut local = Vec::new();
                scan_luma(&up, w2, h2, 0.5, tx as i32, ty as i32, frame, &mut local, false);
                scan_luma(&up, w2, h2, 0.5, tx as i32, ty as i32, frame, &mut local, true);
                local
            })
            .collect();
        for local in tile_targets {
            targets.extend(local);
        }
    }

    // Deduplicate overlapping detections with the same text
    let mut deduped: Vec<QrCodeTarget> = Vec::new();
    for t in targets {
        let duplicate = deduped.iter().any(|existing| {
            existing.text == t.text && {
                let inter = existing.bounds.intersect(t.bounds);
                let a = (inter.width as i64) * (inter.height as i64);
                let min_a = ((existing.bounds.width as i64) * (existing.bounds.height as i64))
                    .min((t.bounds.width as i64) * (t.bounds.height as i64));
                min_a > 0 && a * 2 >= min_a
            }
        });
        if !duplicate {
            deduped.push(t);
        }
    }

    deduped.sort_by_key(|t| (t.bounds.top(), t.bounds.left()));
    deduped
}

fn upscale_luma_2x(
    luma: &[u8],
    full_w: usize,
    _full_h: usize,
    ox: usize,
    oy: usize,
    tw: usize,
    th: usize,
) -> (Vec<u8>, u32, u32) {
    let w2 = tw * 2;
    let h2 = th * 2;
    let mut up = vec![0u8; w2 * h2];
    let max_x = tw.saturating_sub(1);
    let max_y = th.saturating_sub(1);
    for y in 0..h2 {
        let sy = (y as f32 * 0.5).min(max_y as f32);
        let y0 = sy as usize;
        let y1 = (y0 + 1).min(max_y);
        let fy = sy - y0 as f32;
        let row0 = (oy + y0) * full_w + ox;
        let row1 = (oy + y1) * full_w + ox;
        let dst = &mut up[y * w2..(y + 1) * w2];
        for x in 0..w2 {
            let sx = (x as f32 * 0.5).min(max_x as f32);
            let x0 = sx as usize;
            let x1 = (x0 + 1).min(max_x);
            let fx = sx - x0 as f32;
            let v00 = luma[row0 + x0] as f32;
            let v10 = luma[row0 + x1] as f32;
            let v01 = luma[row1 + x0] as f32;
            let v11 = luma[row1 + x1] as f32;
            let v = v00 * (1.0 - fx) * (1.0 - fy)
                + v10 * fx * (1.0 - fy)
                + v01 * (1.0 - fx) * fy
                + v11 * fx * fy;
            dst[x] = v.round().clamp(0.0, 255.0) as u8;
        }
    }
    (up, w2 as u32, h2 as u32)
}

fn scan_luma(
    luma: &[u8],
    width: u32,
    height: u32,
    coord_scale: f32,
    offset_x: i32,
    offset_y: i32,
    frame: RectI,
    out: &mut Vec<QrCodeTarget>,
    inverted: bool,
) {
    let mut formats = HashSet::new();
    formats.insert(BarcodeFormat::QR_CODE);
    let hints = DecodeHints {
        PossibleFormats: Some(formats),
        TryHarder: Some(true),
        ..Default::default()
    };

    let data: Vec<u8> = if inverted {
        luma.iter().map(|&v| 255 - v).collect()
    } else {
        luma.to_vec()
    };
    let source = Luma8LuminanceSource::new(data, width, height);
    let mut reader = GenericMultipleBarcodeReader::new(QRCodeReader::default());
    let mut bitmap = BinaryBitmap::new(HybridBinarizer::new(source));
    let results = reader.decode_multiple_with_hints(&mut bitmap, &hints);

    let Ok(codes) = results else {
        return;
    };

    for code in codes {
        let text = code.getText().to_string();
        if text.is_empty() {
            continue;
        }
        let pts = code.getRXingResultPoints();
        if pts.len() < 3 {
            continue;
        }
        let mut min_x = f32::MAX;
        let mut max_x = f32::MIN;
        let mut min_y = f32::MAX;
        let mut max_y = f32::MIN;
        for p in pts {
            let x = p.x * coord_scale + offset_x as f32;
            let y = p.y * coord_scale + offset_y as f32;
            min_x = min_x.min(x);
            max_x = max_x.max(x);
            min_y = min_y.min(y);
            max_y = max_y.max(y);
        }
        let mut bounds = RectI::from_ltrb(
            min_x.floor() as i32,
            min_y.floor() as i32,
            max_x.ceil() as i32,
            max_y.ceil() as i32,
        );
        if bounds.is_empty() {
            continue;
        }
        // QR finder patterns sit 3.5 modules inside the outer edge; expand to include the full code + quiet zone.
        let pad = (bounds.width.min(bounds.height) / 5).max(8);
        bounds = bounds.inflate(pad, pad).intersect(frame);
        if !bounds.is_empty() {
            out.push(QrCodeTarget { bounds, text });
        }
    }
}

pub fn encode_qr_bgra(content: &str, size: u32) -> Result<RawBgraImage, String> {
    use rxing::qrcode::QRCodeWriter;
    use rxing::Writer;

    let writer = QRCodeWriter;
    let matrix = writer
        .encode(content, &BarcodeFormat::QR_CODE, size as i32, size as i32)
        .map_err(|e| format!("QR encode failed: {e}"))?;
    let w = matrix.getWidth();
    let h = matrix.getHeight();
    let pad = 30u32;
    let total_w = w + pad * 2;
    let total_h = h + pad * 2;
    let stride = (total_w * 4) as usize;
    let mut data = vec![255u8; total_h as usize * stride];
    for y in 0..h {
        for x in 0..w {
            if matrix.get(x, y) {
                let idx = (y + pad) as usize * stride + (x + pad) as usize * 4;
                data[idx] = 0;
                data[idx + 1] = 0;
                data[idx + 2] = 0;
                data[idx + 3] = 255;
            }
        }
    }
    Ok(RawBgraImage { data, width: total_w, height: total_h, stride })
}
