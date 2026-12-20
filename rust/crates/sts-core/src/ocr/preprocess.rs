use fast_image_resize::images::{Image, ImageRef};
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use ndarray::Array4;

use crate::models::{PointI, RawBgraImage};

#[derive(Debug, Clone, Copy)]
pub struct Mat3 {
    pub m: [f32; 9],
}

impl Mat3 {
    pub const IDENTITY: Self = Self {
        m: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
    };

    pub fn map_point(self, x: f32, y: f32) -> (f32, f32) {
        let m = self.m;
        let nx = m[0] * x + m[1] * y + m[2];
        let ny = m[3] * x + m[4] * y + m[5];
        let nw = m[6] * x + m[7] * y + m[8];
        if nw.abs() > 1e-8 {
            (nx / nw, ny / nw)
        } else {
            (nx, ny)
        }
    }

    pub fn try_invert(self) -> Option<Self> {
        let m = self.m;
        let c00 = m[4] * m[8] - m[5] * m[7];
        let c01 = -(m[3] * m[8] - m[5] * m[6]);
        let c02 = m[3] * m[7] - m[4] * m[6];
        let det = m[0] * c00 + m[1] * c01 + m[2] * c02;
        if det.abs() < 1e-10 {
            return None;
        }
        let inv_det = 1.0 / det;
        let c10 = -(m[1] * m[8] - m[2] * m[7]);
        let c11 = m[0] * m[8] - m[2] * m[6];
        let c12 = -(m[0] * m[7] - m[1] * m[6]);
        let c20 = m[1] * m[5] - m[2] * m[4];
        let c21 = -(m[0] * m[5] - m[2] * m[3]);
        let c22 = m[0] * m[4] - m[1] * m[3];
        Some(Self {
            m: [
                c00 * inv_det,
                c10 * inv_det,
                c20 * inv_det,
                c01 * inv_det,
                c11 * inv_det,
                c21 * inv_det,
                c02 * inv_det,
                c12 * inv_det,
                c22 * inv_det,
            ],
        })
    }
}

#[derive(Debug, Clone, Copy)]
pub struct CropContext {
    pub left: i32,
    pub top: i32,
    pub part_img_width: i32,
    pub part_img_height: i32,
    /// Inverse perspective matrix mapping rectified part_img coords -> img_crop coords.
    pub inv_perspective: Mat3,
    pub has_perspective: bool,
    pub rotated_90: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct ScaleParam {
    pub src_width: i32,
    pub src_height: i32,
    pub dst_width: i32,
    pub dst_height: i32,
    pub scale_width: f32,
    pub scale_height: f32,
}

impl ScaleParam {
    pub fn for_max_side(src_w: i32, src_h: i32, max_side: i32) -> Self {
        Self::scaled(src_w, src_h, max_side, cfg!(feature = "ocr-rounding"))
    }

    pub(super) fn scaled(src_w: i32, src_h: i32, max_side: i32, fixed: bool) -> Self {
        let mut dst_w = src_w;
        let mut dst_h = src_h;
        if dst_w > dst_h {
            let scale = max_side as f32 / dst_w as f32;
            dst_w = max_side;
            dst_h = (dst_h as f32 * scale) as i32;
        } else {
            let scale = max_side as f32 / dst_h as f32;
            dst_h = max_side;
            dst_w = (dst_w as f32 * scale) as i32;
        }
        // Integer division already rounds down. Aligned sizes must not shrink.
        let align = |side: i32| {
            let blocks = side / 32;
            let legacy_extra_block = i32::from(!fixed && side % 32 != 0);
            (blocks - legacy_extra_block).max(1) * 32
        };
        let dst_w = align(dst_w);
        let dst_h = align(dst_h);
        Self {
            src_width: src_w,
            src_height: src_h,
            dst_width: dst_w,
            dst_height: dst_h,
            scale_width: dst_w as f32 / src_w as f32,
            scale_height: dst_h as f32 / src_h as f32,
        }
    }

    pub fn adaptive(src_w: i32, src_h: i32, limit_side_len: i32) -> Self {
        let min_wh = src_w.min(src_h);
        let ratio = if limit_side_len > 0 && min_wh < limit_side_len {
            limit_side_len as f32 / min_wh as f32
        } else {
            1.0
        };
        let dst_w = round_to_32((src_w as f32 * ratio) as i32);
        let dst_h = round_to_32((src_h as f32 * ratio) as i32);
        Self {
            src_width: src_w,
            src_height: src_h,
            dst_width: dst_w,
            dst_height: dst_h,
            scale_width: dst_w as f32 / src_w as f32,
            scale_height: dst_h as f32 / src_h as f32,
        }
    }
}

pub fn round_to_32(v: i32) -> i32 {
    (((v as f64 / 32.0).round() as i32) * 32).max(32)
}

pub fn build_norm_lut(mean: [f32; 3], std: [f32; 3]) -> [[f32; 256]; 3] {
    let mut lut = [[0.0f32; 256]; 3];
    for ch in 0..3 {
        let inv = 1.0 / std[ch];
        for v in 0..256 {
            lut[ch][v] = (v as f32 - mean[ch]) * inv;
        }
    }
    lut
}

/// SIMD bilinear resize for packed BGRA8888 images.
pub fn resize_bgra(src: &RawBgraImage, dst_w: u32, dst_h: u32) -> RawBgraImage {
    if src.width == dst_w && src.height == dst_h && src.stride == (src.width as usize) * 4 {
        return src.clone();
    }
    let packed;
    let pixels = if src.stride == (src.width as usize) * 4 {
        src.data.as_slice()
    } else {
        let row_bytes = (src.width as usize) * 4;
        let mut buf = vec![0u8; row_bytes * (src.height as usize)];
        for y in 0..(src.height as usize) {
            buf[y * row_bytes..(y + 1) * row_bytes]
                .copy_from_slice(&src.data[y * src.stride..y * src.stride + row_bytes]);
        }
        packed = buf;
        packed.as_slice()
    };

    let src_img = ImageRef::new(src.width, src.height, pixels, PixelType::U8x4)
        .expect("valid src image");
    let mut dst_img = Image::new(dst_w, dst_h, PixelType::U8x4);
    let mut resizer = Resizer::new();
    let opts = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::Bilinear));
    resizer.resize(&src_img, &mut dst_img, Some(&opts)).expect("resize");

    RawBgraImage {
        data: dst_img.into_vec(),
        width: dst_w,
        height: dst_h,
        stride: (dst_w as usize) * 4,
    }
}

/// Fast LUT planar CHW normalization for packed or strided BGRA8888 into `[1, 3, H, W]`.
pub fn normalize_bgra_to_chw(src: &RawBgraImage, lut: &[[f32; 256]; 3]) -> Array4<f32> {
    let h = src.height as usize;
    let w = src.width as usize;
    let plane = h * w;
    let mut buf = vec![0.0f32; 3 * plane];
    let (p0, rest) = buf.split_at_mut(plane);
    let (p1, p2) = rest.split_at_mut(plane);
    let l0 = &lut[0];
    let l1 = &lut[1];
    let l2 = &lut[2];

    for r in 0..h {
        let row_src = &src.data[r * src.stride..r * src.stride + w * 4];
        let row_off = r * w;
        let d0 = &mut p0[row_off..row_off + w];
        let d1 = &mut p1[row_off..row_off + w];
        let d2 = &mut p2[row_off..row_off + w];
        for c in 0..w {
            let px = c * 4;
            d0[c] = l0[row_src[px] as usize];
            d1[c] = l1[row_src[px + 1] as usize];
            d2[c] = l2[row_src[px + 2] as usize];
        }
    }

    Array4::from_shape_vec((1, 3, h, w), buf).expect("valid CHW shape")
}

pub fn resize_within_bounds(src: &RawBgraImage, min_side: i32, max_side: i32) -> (RawBgraImage, f32, f32) {
    let mut dst_w = src.width as i32;
    let mut dst_h = src.height as i32;
    let max_v = dst_w.max(dst_h);
    if max_side > 0 && max_v > max_side {
        let ratio = max_side as f32 / max_v as f32;
        dst_w = (dst_w as f32 * ratio) as i32;
        dst_h = (dst_h as f32 * ratio) as i32;
    }
    let min_v = dst_w.min(dst_h);
    if min_side > 0 && min_v < min_side {
        let ratio = min_side as f32 / min_v as f32;
        dst_w = (dst_w as f32 * ratio) as i32;
        dst_h = (dst_h as f32 * ratio) as i32;
    }
    dst_w = round_to_32(dst_w);
    dst_h = round_to_32(dst_h);
    if dst_w == src.width as i32 && dst_h == src.height as i32 {
        return (src.clone(), 1.0, 1.0);
    }
    let resized = resize_bgra(src, dst_w as u32, dst_h as u32);
    let rw = src.width as f32 / dst_w as f32;
    let rh = src.height as f32 / dst_h as f32;
    (resized, rw, rh)
}

pub fn apply_vertical_letterbox(src: &RawBgraImage, wh_ratio: f32, min_height: i32) -> (RawBgraImage, i32) {
    let (image, top) = letterbox(std::borrow::Cow::Borrowed(src), wh_ratio, min_height);
    (image.into_owned(), top)
}

pub(super) fn letterbox(
    src: std::borrow::Cow<'_, RawBgraImage>, wh_ratio: f32, min_height: i32,
) -> (std::borrow::Cow<'_, RawBgraImage>, i32) {
    let w = src.width as i32;
    let h = src.height as i32;
    let too_wide = wh_ratio > 0.0 && (w as f32 / h as f32) > wh_ratio;
    let too_short = h <= min_height;
    if !too_wide && !too_short {
        return (src, 0);
    }
    let ref_w = if wh_ratio > 0.0 {
        (w as f32 / wh_ratio) as i32
    } else {
        min_height
    };
    let new_h = ref_w.max(min_height) * 2;
    let pad_h = (new_h - h).abs() / 2;
    if pad_h <= 0 {
        return (src, 0);
    }
    let total_h = (h + 2 * pad_h) as usize;
    let stride = (src.width as usize) * 4;
    let mut data = vec![255u8; total_h * stride];
    for y in 0..(src.height as usize) {
        let dst_y = y + pad_h as usize;
        data[dst_y * stride..(dst_y + 1) * stride]
            .copy_from_slice(&src.data[y * src.stride..y * src.stride + stride]);
    }
    (
        std::borrow::Cow::Owned(RawBgraImage {
            data,
            width: src.width,
            height: total_h as u32,
            stride,
        }),
        pad_h,
    )
}

/// Forward perspective matrix mapping rectified `(0..w, 0..h)` -> crop quad `(tl, tr, br, bl)`.
fn quad_perspective_from_rect(tl: PointI, tr: PointI, br: PointI, bl: PointI, w: f32, h: f32) -> Mat3 {
    let (x1, y1) = (tl.x as f32, tl.y as f32);
    let (x2, y2) = (tr.x as f32, tr.y as f32);
    let (x3, y3) = (br.x as f32, br.y as f32);
    let (x4, y4) = (bl.x as f32, bl.y as f32);

    let dw = x2 * y3 * w + y2 * x4 * w - y3 * x4 * w - x2 * y4 * w - y2 * w * x3 + y4 * w * x3;
    let dh = x2 * y3 * h + y2 * x4 * h - y3 * x4 * h - x2 * y4 * h - y2 * h * x3 + y4 * h * x3;
    if dw.abs() < 1e-6 || dh.abs() < 1e-6 {
        return Mat3::IDENTITY;
    }

    let scale_x = (y1 * x2 * x4 - x1 * y2 * x4 + x1 * y3 * x4 - x2 * y3 * x4 - y1 * x2 * x3
        + x1 * y2 * x3 - x1 * y4 * x3 + x2 * y4 * x3)
        / dw;
    let skew_x = (-x1 * x2 * y3 - y1 * x2 * x4 + x2 * y3 * x4 + x1 * x2 * y4 + x1 * y2 * x3
        + y1 * x4 * x3 - y2 * x4 * x3 - x1 * y4 * x3)
        / dh;
    let skew_y = (-y1 * x2 * y3 + x1 * y2 * y3 + y1 * y3 * x4 - y2 * y3 * x4 + y1 * x2 * y4
        - x1 * y2 * y4 - y1 * y4 * x3 + y2 * y4 * x3)
        / dw;
    let scale_y = (-y1 * x2 * y3 - y1 * y2 * x4 + y1 * y3 * x4 + x1 * y2 * y4 - x1 * y3 * y4
        + x2 * y3 * y4 + y1 * y2 * x3 - y2 * y4 * x3)
        / dh;
    let persp0 = (x1 * y3 - x2 * y3 + y1 * x4 - y2 * x4 - x1 * y4 + x2 * y4 - y1 * x3 + y2 * x3) / dw;
    let persp1 = (-y1 * x2 + x1 * y2 - x1 * y3 - y2 * x4 + y3 * x4 + x2 * y4 + y1 * x3 - y4 * x3) / dh;

    Mat3 {
        m: [scale_x, skew_x, x1, skew_y, scale_y, y1, persp0, persp1, 1.0],
    }
}

fn rotate_cw_90(src: &RawBgraImage) -> RawBgraImage {
    let sw = src.width as usize;
    let sh = src.height as usize;
    let dw = sh;
    let dh = sw;
    let d_stride = dw * 4;
    let mut dst = vec![0u8; dh * d_stride];
    for sy in 0..sh {
        let dx = sh - 1 - sy;
        let s_row = sy * src.stride;
        for sx in 0..sw {
            let dy = sx;
            let s_off = s_row + sx * 4;
            let d_off = dy * d_stride + dx * 4;
            dst[d_off..d_off + 4].copy_from_slice(&src.data[s_off..s_off + 4]);
        }
    }
    RawBgraImage {
        data: dst,
        width: dw as u32,
        height: dh as u32,
        stride: d_stride,
    }
}

pub fn get_rotate_crop_image(src: &RawBgraImage, box4: &[PointI; 4]) -> Option<(RawBgraImage, CropContext)> {
    let left = box4.iter().map(|p| p.x).min()?.clamp(0, src.width as i32 - 1);
    let right = box4.iter().map(|p| p.x).max()?.clamp(left + 1, src.width as i32);
    let top = box4.iter().map(|p| p.y).min()?.clamp(0, src.height as i32 - 1);
    let bottom = box4.iter().map(|p| p.y).max()?.clamp(top + 1, src.height as i32);
    let cw = (right - left) as usize;
    let ch = (bottom - top) as usize;
    if cw == 0 || ch == 0 {
        return None;
    }

    let p0 = PointI::new(box4[0].x - left, box4[0].y - top);
    let p1 = PointI::new(box4[1].x - left, box4[1].y - top);
    let p2 = PointI::new(box4[2].x - left, box4[2].y - top);
    let p3 = PointI::new(box4[3].x - left, box4[3].y - top);

    // Axis-aligned fast path (95%+ of desktop screenshot text boxes): zero perspective warp.
    let axis_aligned = p0.x == 0
        && p0.y == 0
        && p1.x == cw as i32
        && p1.y == 0
        && p2.x == cw as i32
        && p2.y == ch as i32
        && p3.x == 0
        && p3.y == ch as i32;

    if axis_aligned {
        let stride = cw * 4;
        let mut data = vec![0u8; ch * stride];
        for y in 0..ch {
            let s_off = (top as usize + y) * src.stride + (left as usize) * 4;
            data[y * stride..(y + 1) * stride].copy_from_slice(&src.data[s_off..s_off + stride]);
        }
        let img = RawBgraImage {
            data,
            width: cw as u32,
            height: ch as u32,
            stride,
        };
        let rotated = (img.height as f64) >= (img.width as f64) * 1.5;
        let ctx = CropContext {
            left,
            top,
            part_img_width: cw as i32,
            part_img_height: ch as i32,
            inv_perspective: Mat3::IDENTITY,
            has_perspective: false,
            rotated_90: rotated,
        };
        return Some((if rotated { rotate_cw_90(&img) } else { img }, ctx));
    }

    let out_w = ((((p0.x - p1.x).pow(2) + (p0.y - p1.y).pow(2)) as f32).sqrt() as i32).max(1);
    let out_h = ((((p0.x - p3.x).pow(2) + (p0.y - p3.y).pow(2)) as f32).sqrt() as i32).max(1);

    // `inv_m` maps rectified dst pixel (x, y) -> crop-local src pixel (sx, sy).
    let inv_m = quad_perspective_from_rect(p0, p1, p2, p3, out_w as f32, out_h as f32);
    let stride = (out_w as usize) * 4;
    let mut data = vec![0u8; (out_h as usize) * stride];
    let max_sx = (src.width as i32 - 1) as f32;
    let max_sy = (src.height as i32 - 1) as f32;

    for dy in 0..(out_h as usize) {
        let d_row = dy * stride;
        for dx in 0..(out_w as usize) {
            let (cx, cy) = inv_m.map_point(dx as f32, dy as f32);
            let sx = (cx + left as f32).clamp(0.0, max_sx);
            let sy = (cy + top as f32).clamp(0.0, max_sy);
            let x0 = sx as usize;
            let y0 = sy as usize;
            let x1 = (x0 + 1).min(src.width as usize - 1);
            let y1 = (y0 + 1).min(src.height as usize - 1);
            let fx = sx - x0 as f32;
            let fy = sy - y0 as f32;
            let w00 = (1.0 - fx) * (1.0 - fy);
            let w10 = fx * (1.0 - fy);
            let w01 = (1.0 - fx) * fy;
            let w11 = fx * fy;
            let o00 = y0 * src.stride + x0 * 4;
            let o10 = y0 * src.stride + x1 * 4;
            let o01 = y1 * src.stride + x0 * 4;
            let o11 = y1 * src.stride + x1 * 4;
            let d_off = d_row + dx * 4;
            for ch_i in 0..3 {
                let v = src.data[o00 + ch_i] as f32 * w00
                    + src.data[o10 + ch_i] as f32 * w10
                    + src.data[o01 + ch_i] as f32 * w01
                    + src.data[o11 + ch_i] as f32 * w11;
                data[d_off + ch_i] = v.round().clamp(0.0, 255.0) as u8;
            }
            data[d_off + 3] = 255;
        }
    }

    let img = RawBgraImage {
        data,
        width: out_w as u32,
        height: out_h as u32,
        stride,
    };
    let rotated = (img.height as f64) >= (img.width as f64) * 1.5;
    let ctx = CropContext {
        left,
        top,
        part_img_width: out_w,
        part_img_height: out_h,
        inv_perspective: inv_m,
        has_perspective: true,
        rotated_90: rotated,
    };
    Some((if rotated { rotate_cw_90(&img) } else { img }, ctx))
}
