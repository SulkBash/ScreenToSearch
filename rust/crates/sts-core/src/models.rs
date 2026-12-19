use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PixelBounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl PixelBounds {
    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self { x, y, width, height }
    }

    pub fn offset(self, dx: f64, dy: f64) -> Self {
        Self {
            x: self.x + dx,
            y: self.y + dy,
            width: self.width,
            height: self.height,
        }
    }

    pub fn right(self) -> f64 {
        self.x + self.width
    }

    pub fn bottom(self) -> f64 {
        self.y + self.height
    }

    pub fn to_rect_i32(self) -> RectI {
        let left = self.x.floor() as i32;
        let top = self.y.floor() as i32;
        let right = (self.x + self.width).ceil() as i32;
        let bottom = (self.y + self.height).ceil() as i32;
        RectI {
            x: left,
            y: top,
            width: (right - left).max(0),
            height: (bottom - top).max(0),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct RectI {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl RectI {
    pub const fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self { x, y, width, height }
    }

    pub fn from_ltrb(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            x: left,
            y: top,
            width: (right - left).max(0),
            height: (bottom - top).max(0),
        }
    }

    pub const fn left(self) -> i32 {
        self.x
    }
    pub const fn top(self) -> i32 {
        self.y
    }
    pub const fn right(self) -> i32 {
        self.x + self.width
    }
    pub const fn bottom(self) -> i32 {
        self.y + self.height
    }
    pub const fn is_empty(self) -> bool {
        self.width <= 0 || self.height <= 0
    }

    pub fn contains_pt(self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.x + self.width && py >= self.y && py < self.y + self.height
    }

    pub fn inflate(self, dx: i32, dy: i32) -> Self {
        Self {
            x: self.x - dx,
            y: self.y - dy,
            width: self.width + dx * 2,
            height: self.height + dy * 2,
        }
    }

    pub fn intersect(self, other: Self) -> Self {
        let left = self.left().max(other.left());
        let top = self.top().max(other.top());
        let right = self.right().min(other.right());
        let bottom = self.bottom().min(other.bottom());
        if right <= left || bottom <= top {
            Self::default()
        } else {
            Self::from_ltrb(left, top, right, bottom)
        }
    }

    pub fn union(self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        Self::from_ltrb(
            self.left().min(other.left()),
            self.top().min(other.top()),
            self.right().max(other.right()),
            self.bottom().max(other.bottom()),
        )
    }

    pub fn intersects(self, other: Self) -> bool {
        !self.intersect(other).is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PointI {
    pub x: i32,
    pub y: i32,
}

impl PointI {
    pub const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrCharacter {
    pub text: String,
    pub bounds: PixelBounds,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrWord {
    pub text: String,
    pub bounds: PixelBounds,
    pub space_before: Option<bool>,
    pub characters: Option<Vec<OcrCharacter>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrLine {
    pub text: String,
    pub bounds: PixelBounds,
    pub words: Vec<OcrWord>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct OcrDocument {
    pub text: String,
    pub lines: Vec<OcrLine>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum BarcodeKind {
    #[default]
    QrCode,
    DataMatrix,
    Aztec,
    Pdf417,
    Ean13,
    Ean8,
    UpcA,
    UpcE,
    Code128,
    Code39,
    Code93,
    Itf,
    Codabar,
    Other,
}

impl BarcodeKind {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::QrCode => "QR Code",
            Self::DataMatrix => "Data Matrix",
            Self::Aztec => "Aztec",
            Self::Pdf417 => "PDF417",
            Self::Ean13 => "EAN-13",
            Self::Ean8 => "EAN-8",
            Self::UpcA => "UPC-A",
            Self::UpcE => "UPC-E",
            Self::Code128 => "Code 128",
            Self::Code39 => "Code 39",
            Self::Code93 => "Code 93",
            Self::Itf => "ITF",
            Self::Codabar => "Codabar",
            Self::Other => "Barcode",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct QrCodeTarget {
    pub bounds: RectI,
    pub text: String,
    #[serde(default)]
    pub format: BarcodeKind,
}

#[derive(Debug, Clone)]
pub struct RawBgraImage {
    pub data: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub stride: usize,
}

impl RawBgraImage {
    pub fn from_encoded(bytes: &[u8]) -> Result<Self, String> {
        let dyn_img = image::load_from_memory(bytes).map_err(|e| format!("Image decode failed: {e}"))?;
        let rgba = dyn_img.to_rgba8();
        let (width, height) = rgba.dimensions();
        let stride = (width as usize) * 4;
        let mut data = rgba.into_raw();
        // Convert RGBA -> BGRA in-place
        for px in data.chunks_exact_mut(4) {
            px.swap(0, 2);
        }
        Ok(Self { data, width, height, stride })
    }

    pub fn pixel_rgb(&self, x: i32, y: i32) -> Option<(u8, u8, u8)> {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return None;
        }
        let off = (y as usize) * self.stride + (x as usize) * 4;
        if off + 3 >= self.data.len() {
            return None;
        }
        Some((self.data[off + 2], self.data[off + 1], self.data[off]))
    }

    pub fn crop(&self, bounds: RectI, lasso: Option<&[PointI]>, white_outside: bool) -> Result<Self, String> {
        let frame = RectI::new(0, 0, self.width as i32, self.height as i32);
        let rect = bounds.intersect(frame);
        if rect.is_empty() {
            return Err("Selection has no pixels.".to_string());
        }
        let w = rect.width as usize;
        let h = rect.height as usize;
        let stride = w * 4;
        let mut out = vec![0u8; h * stride];
        let bg: [u8; 4] = if white_outside { [255, 255, 255, 255] } else { [0, 0, 0, 0] };

        if let Some(poly) = lasso.filter(|p| p.len() >= 3) {
            for y in 0..h {
                let sy = rect.y + y as i32;
                let src_row = (sy as usize) * self.stride;
                let dst_row = y * stride;
                for x in 0..w {
                    let sx = rect.x + x as i32;
                    let dst_off = dst_row + x * 4;
                    if point_in_polygon(sx as f32 + 0.5, sy as f32 + 0.5, poly) {
                        let src_off = src_row + (sx as usize) * 4;
                        out[dst_off..dst_off + 3].copy_from_slice(&self.data[src_off..src_off + 3]);
                        out[dst_off + 3] = 255;
                    } else {
                        out[dst_off..dst_off + 4].copy_from_slice(&bg);
                    }
                }
            }
        } else {
            for y in 0..h {
                let sy = (rect.y + y as i32) as usize;
                let src_off = sy * self.stride + (rect.x as usize) * 4;
                let dst_off = y * stride;
                out[dst_off..dst_off + stride].copy_from_slice(&self.data[src_off..src_off + stride]);
                for px in out[dst_off..dst_off + stride].chunks_exact_mut(4) {
                    px[3] = 255;
                }
            }
        }

        Ok(Self {
            data: out,
            width: rect.width as u32,
            height: rect.height as u32,
            stride,
        })
    }
}

pub fn point_in_polygon(px: f32, py: f32, poly: &[PointI]) -> bool {
    let mut inside = false;
    let n = poly.len();
    let mut j = n - 1;
    for i in 0..n {
        let xi = poly[i].x as f32;
        let yi = poly[i].y as f32;
        let xj = poly[j].x as f32;
        let yj = poly[j].y as f32;
        let intersect = ((yi > py) != (yj > py)) && (px < (xj - xi) * (py - yi) / (yj - yi) + xi);
        if intersect {
            inside = !inside;
        }
        j = i;
    }
    inside
}
