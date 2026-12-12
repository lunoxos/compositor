use smithay::utils::{Buffer, Logical, Point, Rectangle, Size};

pub const FLAG_ACTIVE: u32 = 1;
pub const FLAG_TILED: u32 = 4;
pub const MAX_SHADOW_REACH: i32 = 512;
pub const MAX_SHADOW_CORNER: i32 = 256;
const MIDDLE: i32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ShadowRequest {
    pub scale: i32,
    pub active: bool,
    pub tiled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShadowShape {
    pub insets: [i32; 4],
    pub corner: i32,
}

pub fn encode_shadow_request(id: u32, request: &ShadowRequest) -> Vec<u8> {
    let mut flags = 0;
    if request.active {
        flags |= FLAG_ACTIVE;
    }
    if request.tiled {
        flags |= FLAG_TILED;
    }
    format!("SHADOW {id} {} {flags}\n", request.scale.clamp(1, 4)).into_bytes()
}

fn spans(before: i32, corner: i32, after: i32) -> [(i32, i32); 3] {
    [
        (0, before + corner),
        (before + corner, MIDDLE),
        (before + corner + MIDDLE, corner + after),
    ]
}

fn grid(columns: [(i32, i32); 3], rows: [(i32, i32); 3]) -> [Rectangle<i32, Logical>; 8] {
    let cell = |(x, w): (i32, i32), (y, h): (i32, i32)| Rectangle::new(Point::from((x, y)), Size::from((w, h)));
    [
        cell(columns[0], rows[0]),
        cell(columns[1], rows[0]),
        cell(columns[2], rows[0]),
        cell(columns[0], rows[1]),
        cell(columns[2], rows[1]),
        cell(columns[0], rows[2]),
        cell(columns[1], rows[2]),
        cell(columns[2], rows[2]),
    ]
}

impl ShadowShape {
    pub fn is_empty(&self) -> bool {
        self.insets == [0; 4]
    }

    pub fn is_valid(&self) -> bool {
        self.insets.iter().all(|inset| (0..=MAX_SHADOW_REACH).contains(inset))
            && (1..=MAX_SHADOW_CORNER).contains(&self.corner)
    }

    pub fn image_size(&self) -> Size<i32, Logical> {
        let [left, top, right, bottom] = self.insets;
        let inner = self.corner * 2 + MIDDLE;
        Size::from((left + inner + right, top + inner + bottom))
    }

    pub fn source_pieces(&self) -> [Rectangle<i32, Logical>; 8] {
        let [left, top, right, bottom] = self.insets;
        grid(spans(left, self.corner, right), spans(top, self.corner, bottom))
    }

    pub fn destination_pieces(&self, shadow_box: Rectangle<i32, Logical>) -> Option<[Rectangle<i32, Logical>; 8]> {
        let [left, top, right, bottom] = self.insets;
        let corner = self.corner;
        let middle_w = shadow_box.size.w - corner * 2;
        let middle_h = shadow_box.size.h - corner * 2;
        if middle_w < 0 || middle_h < 0 {
            return None;
        }
        let x = shadow_box.loc.x;
        let y = shadow_box.loc.y;
        let columns = [
            (x - left, left + corner),
            (x + corner, middle_w),
            (x + corner + middle_w, corner + right),
        ];
        let rows = [
            (y - top, top + corner),
            (y + corner, middle_h),
            (y + corner + middle_h, corner + bottom),
        ];
        Some(grid(columns, rows))
    }
}

pub fn cut_pieces(pixels: &[u8], width_px: i32, scale: i32, shape: &ShadowShape) -> Vec<(Vec<u8>, Size<i32, Buffer>)> {
    let stride = width_px as usize * 4;
    shape
        .source_pieces()
        .iter()
        .map(|piece| {
            let x = (piece.loc.x * scale) as usize;
            let y = (piece.loc.y * scale) as usize;
            let w = (piece.size.w * scale) as usize;
            let h = (piece.size.h * scale) as usize;
            let mut cut = Vec::with_capacity(w * h * 4);
            for row in y..y + h {
                let start = row * stride + x * 4;
                cut.extend_from_slice(&pixels[start..start + w * 4]);
            }
            (cut, Size::from((w as i32, h as i32)))
        })
        .collect()
}

#[cfg(test)]
#[path = "../../tests/gtk_shadow.rs"]
mod tests;
