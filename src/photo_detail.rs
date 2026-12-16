//! When magnifying large photos, show the original pixels under the brush.
//! Keep the fitted preview for filters and for very wide views.
use super::*;
use ::image::RgbaImage;
use std::collections::HashMap;

const TILE: u32 = 512;
const MAX_TILES: u32 = 32;

#[derive(Default)]
pub(super) struct Detail {
    key: (u64, bool),
    tiles: HashMap<(u32, u32), TextureHandle>,
}

fn range(start: f32, end: f32, length: u32) -> std::ops::Range<u32> {
    let first = (start * length as f32).floor() as u32;
    let last = (end * length as f32).ceil() as u32;
    first / TILE..last.min(length).div_ceil(TILE)
}

impl Detail {
    /// One source pixel of padding around each tile keeps linear filtering
    /// continuous across seams. Draw only the interior, including for alpha.
    pub(super) fn paint(
        &mut self,
        ui: &Ui,
        key: (u64, bool),
        image: &RgbaImage,
        rect: Rect,
        visible: Rect,
    ) -> bool {
        let (w, h) = image.dimensions();
        if w.max(h) <= 1600 || !visible.is_positive() {
            return false;
        }
        let min = (visible.min - rect.min) / rect.size();
        let max = (visible.max - rect.min) / rect.size();
        let cols = range(min.x, max.x, w);
        let rows = range(min.y, max.y, h);
        if cols.len() * rows.len() > MAX_TILES as usize {
            return false;
        }
        if self.key != key {
            self.tiles.clear();
            self.key = key;
        }
        self.tiles
            .retain(|(x, y), _| cols.contains(x) && rows.contains(y));
        let scale = rect.size() / vec2(w as f32, h as f32);
        let painter = ui.painter().with_clip_rect(visible);
        for row in rows {
            for col in cols.clone() {
                let (x, y) = (col * TILE, row * TILE);
                let (right, bottom) = ((x + TILE).min(w), (y + TILE).min(h));
                let (sx, sy) = (x.saturating_sub(1), y.saturating_sub(1));
                let (sw, sh) = ((right + 1).min(w) - sx, (bottom + 1).min(h) - sy);
                let texture = self.tiles.entry((col, row)).or_insert_with(|| {
                    let block = ::image::imageops::crop_imm(image, sx, sy, sw, sh).to_image();
                    ui.ctx().load_texture(
                        "Dettaglio foto",
                        ColorImage::from_rgba_unmultiplied(
                            [sw as usize, sh as usize],
                            block.as_raw(),
                        ),
                        TextureOptions::LINEAR,
                    )
                });
                let point = |x, y| rect.min + vec2(x as f32, y as f32) * scale;
                let uv =
                    |x: u32, y: u32| pos2((x - sx) as f32 / sw as f32, (y - sy) as f32 / sh as f32);
                painter.image(
                    texture.id(),
                    Rect::from_min_max(point(x, y), point(right, bottom)),
                    Rect::from_min_max(uv(x, y), uv(right, bottom)),
                    WHITE,
                );
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_loads_only_visible_tiles_and_refreshes_after_a_stroke() {
        let ctx = Context::default();
        let mut detail = Detail::default();
        let image = RgbaImage::new(2049, 520);
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(2049., 520.));
        let _ = ctx.run(Default::default(), |ctx| {
            CentralPanel::default().show(ctx, |ui| {
                let visible = Rect::from_min_max(pos2(1536., 0.), rect.max);
                assert!(detail.paint(ui, (1, false), &image, rect, visible));
                assert_eq!(detail.tiles.len(), 4);
                let id = detail.tiles[&(4, 1)].id();
                let edge = Rect::from_min_max(pos2(2048., 512.), rect.max);
                assert!(detail.paint(ui, (1, false), &image, rect, edge));
                assert_eq!(detail.tiles.len(), 1);
                assert_eq!(detail.tiles[&(4, 1)].id(), id);
                assert!(detail.paint(ui, (2, false), &image, rect, edge));
                assert_ne!(detail.tiles[&(4, 1)].id(), id);
            });
        });
    }
}
