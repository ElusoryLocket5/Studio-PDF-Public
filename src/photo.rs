//! Editor raster locale. Le coordinate sono pixel con origine in alto a sinistra.
//! Il PDF viene modificato soltanto quando il chiamante applica l'immagine finale.
use crate::Result;
use image::{imageops, GrayImage, Luma, RgbaImage};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::Arc;

pub const MAX_PIXELS: u64 = 80_000_000;
pub const MAX_SIDE: u32 = 16_384;
const MAX_HISTORY_BYTES: usize = 512 * 1024 * 1024;
const MAX_HISTORY_STEPS: usize = 32;
const MAX_GEOMETRY_STEPS: usize = 512;

#[derive(Clone, Debug, Serialize, Deserialize)]
enum Geometry {
    Crop([u32; 4]),
    Clockwise,
}

/// Formato privato della bozza: non contiene percorsi né riferimenti al PDF.
#[derive(Clone, Serialize, Deserialize)]
pub struct SavedEditor {
    original_pixels: [u32; 2],
    original_rgba: Vec<u8>,
    current_pixels: [u32; 2],
    current_rgba: Vec<u8>,
    geometry: Vec<Geometry>,
}

#[derive(Clone)]
struct State {
    image: Arc<RgbaImage>,
    reference: Arc<GrayImage>,
    geometry: Vec<Geometry>,
    hash: [u8; 32],
}

/// Originale condiviso immutabile e cronologia limitata; nessun oggetto PDFium.
#[derive(Clone)]
pub struct Editor {
    original: Arc<RgbaImage>,
    original_hash: [u8; 32],
    state: State,
    undo: Vec<State>,
    redo: Vec<State>,
}

pub fn validate_pixels([width, height]: [u32; 2]) -> Result<()> {
    if width == 0
        || height == 0
        || width > MAX_SIDE
        || height > MAX_SIDE
        || u64::from(width) * u64::from(height) > MAX_PIXELS
    {
        return Err("Immagine troppo grande o priva di pixel (massimo 80 megapixel e 16.384 pixel per lato).".into());
    }
    Ok(())
}

pub fn validate_image(image: &RgbaImage) -> Result<()> {
    validate_pixels([image.width(), image.height()])?;
    if image.as_raw().len() != image.width() as usize * image.height() as usize * 4 {
        return Err("Il buffer dell’immagine contiene un numero di pixel non valido.".into());
    }
    Ok(())
}

fn digest(image: &RgbaImage) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(image.width().to_le_bytes());
    hash.update(image.height().to_le_bytes());
    hash.update(image.as_raw());
    hash.finalize().into()
}

fn crop_rect(image: &RgbaImage, area: [u32; 4]) -> Result<()> {
    validate_crop(image.dimensions(), area)
}

fn validate_crop(
    (image_width, image_height): (u32, u32),
    [x, y, width, height]: [u32; 4],
) -> Result<()> {
    if width == 0
        || height == 0
        || x.checked_add(width).is_none_or(|right| right > image_width)
        || y.checked_add(height)
            .is_none_or(|bottom| bottom > image_height)
    {
        return Err(
            "Il ritaglio deve contenere almeno un pixel e restare dentro l’immagine.".into(),
        );
    }
    Ok(())
}

impl Editor {
    pub fn new(image: RgbaImage) -> Result<Self> {
        validate_image(&image)?;
        let hash = digest(&image);
        let reference = Arc::new(GrayImage::from_fn(image.width(), image.height(), |x, y| {
            Luma([image.get_pixel(x, y)[3]])
        }));
        let image = Arc::new(image);
        Ok(Self {
            original: image.clone(),
            original_hash: hash,
            state: State {
                image: image.clone(),
                reference,
                geometry: Vec::new(),
                hash,
            },
            undo: Vec::new(),
            redo: Vec::new(),
        })
    }

    pub fn image(&self) -> &RgbaImage {
        &self.state.image
    }

    pub fn pixels(&self) -> [u32; 2] {
        [self.image().width(), self.image().height()]
    }

    pub fn original_pixels(&self) -> [u32; 2] {
        [self.original.width(), self.original.height()]
    }

    pub fn changed(&self) -> bool {
        self.state.hash != self.original_hash || self.geometry_changed()
    }

    pub fn geometry_changed(&self) -> bool {
        let [w, h] = self.original_pixels();
        let initial = [w as f32, 0., 0., h as f32, 0., 0.];
        self.placement(initial).map_or(true, |next| {
            next.iter().zip(initial).any(|(a, b)| (a - b).abs() > 0.001)
        })
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self) -> bool {
        let Some(previous) = self.undo.pop() else {
            return false;
        };
        self.redo.push(std::mem::replace(&mut self.state, previous));
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo.pop() else {
            return false;
        };
        self.undo.push(std::mem::replace(&mut self.state, next));
        true
    }

    fn commit(&mut self, image: RgbaImage, reference: Arc<GrayImage>, geometry: Vec<Geometry>) {
        let hash = digest(&image);
        if hash == self.state.hash && geometry_equal(&geometry, &self.state.geometry) {
            return;
        }
        let state = State {
            image: Arc::new(image),
            reference,
            geometry,
            hash,
        };
        self.undo.push(std::mem::replace(&mut self.state, state));
        self.redo.clear();
        // Count both buffers conservatively. A reference shared with another
        // state is counted again; retaining less history is always safe.
        let cost = |s: &State| s.image.as_raw().len() + s.reference.as_raw().len();
        let mut bytes: usize = self.undo.iter().map(cost).sum();
        while self.undo.len() > MAX_HISTORY_STEPS
            || (bytes > MAX_HISTORY_BYTES && self.undo.len() > 1)
        {
            bytes -= cost(&self.undo.remove(0));
        }
        // A maximum-sized raster and its reference may exceed the budget as a
        // pair. Retain the previous image only when it fits the fixed limit.
        if bytes > MAX_HISTORY_BYTES {
            self.undo.clear();
        }
    }

    pub fn crop(&mut self, area: [u32; 4]) -> Result<()> {
        crop_rect(self.image(), area)?;
        let [x, y, width, height] = area;
        if area == [0, 0, self.image().width(), self.image().height()] {
            return Ok(());
        }
        let mut geometry = self.state.geometry.clone();
        if geometry.len() >= MAX_GEOMETRY_STEPS {
            return Err("Troppe trasformazioni nella stessa sessione fotografica.".into());
        }
        geometry.push(Geometry::Crop(area));
        let image = imageops::crop_imm(self.image(), x, y, width, height).to_image();
        let reference =
            Arc::new(imageops::crop_imm(&*self.state.reference, x, y, width, height).to_image());
        self.commit(image, reference, geometry);
        Ok(())
    }

    pub fn rotate_clockwise(&mut self) -> Result<()> {
        let mut geometry = self.state.geometry.clone();
        if geometry.len() >= 3
            && geometry[geometry.len() - 3..]
                .iter()
                .all(|op| matches!(op, Geometry::Clockwise))
        {
            geometry.truncate(geometry.len() - 3);
        } else {
            if geometry.len() >= MAX_GEOMETRY_STEPS {
                return Err("Troppe trasformazioni nella stessa sessione fotografica.".into());
            }
            geometry.push(Geometry::Clockwise);
        }
        let image = imageops::rotate90(self.image());
        let reference = Arc::new(imageops::rotate90(&*self.state.reference));
        self.commit(image, reference, geometry);
        Ok(())
    }

    /// Matrice PDF risultante. Il ritaglio conserva la posizione dei pixel;
    /// la rotazione scambia le misure fisiche intorno allo stesso centro.
    pub fn placement(&self, mut matrix: [f32; 6]) -> Result<[f32; 6]> {
        if matrix.iter().any(|n| !n.is_finite()) {
            return Err("Matrice immagine non valida.".into());
        }
        let mut pixels = self.original_pixels();
        for operation in &self.state.geometry {
            let [a, b, c, d, e, f] = matrix;
            match *operation {
                Geometry::Crop([x, y, width, height]) => {
                    let sx = width as f32 / pixels[0] as f32;
                    let sy = height as f32 / pixels[1] as f32;
                    let tx = x as f32 / pixels[0] as f32;
                    let ty = 1. - (y + height) as f32 / pixels[1] as f32;
                    matrix = [
                        a * sx,
                        b * sx,
                        c * sy,
                        d * sy,
                        e + a * tx + c * ty,
                        f + b * tx + d * ty,
                    ];
                    pixels = [width, height];
                }
                Geometry::Clockwise => {
                    let width = a.hypot(b);
                    let height = c.hypot(d);
                    if width <= 0.00001 || height <= 0.00001 {
                        return Err("L’immagine non ha dimensioni modificabili.".into());
                    }
                    let sx = height / width;
                    let sy = width / height;
                    matrix = [
                        a * sx,
                        b * sx,
                        c * sy,
                        d * sy,
                        e + (a + c - a * sx - c * sy) * 0.5,
                        f + (b + d - b * sx - d * sy) * 0.5,
                    ];
                    pixels.swap(0, 1);
                }
            }
        }
        let determinant = matrix[0] * matrix[3] - matrix[1] * matrix[2];
        if matrix.iter().any(|n| !n.is_finite()) || determinant.abs() < 0.000001 {
            return Err("Geometria dell’immagine non valida.".into());
        }
        Ok(matrix)
    }

    /// Timbro clone: il campione iniziale segue il tratto con scostamento fisso.
    /// Tutti i campioni provengono dal buffer prima del tratto (niente feedback).
    pub fn clone_stroke(
        &mut self,
        source: [f32; 2],
        points: &[[f32; 2]],
        radius: f32,
        opacity: f32,
    ) -> Result<()> {
        let [width, height] = self.pixels();
        if source.iter().any(|n| !n.is_finite())
            || source[0] < 0.
            || source[1] < 0.
            || source[0] >= width as f32
            || source[1] >= height as f32
        {
            return Err("Scegli una sorgente del timbro dentro la foto.".into());
        }
        let coverage = brush(self.pixels(), points, radius, opacity)?;
        let Some(first) = points.first() else {
            return Ok(());
        };
        let delta = [source[0] - first[0], source[1] - first[1]];
        let mut image = self.image().clone();
        for (x, y, pixel) in image.enumerate_pixels_mut() {
            let weight = coverage[(y * width + x) as usize];
            if weight == 0 {
                continue;
            }
            let sx = (x as f32 + delta[0]).round() as i64;
            let sy = (y as f32 + delta[1]).round() as i64;
            if sx < 0 || sy < 0 || sx >= i64::from(width) || sy >= i64::from(height) {
                continue;
            }
            let sample = self.image().get_pixel(sx as u32, sy as u32);
            for channel in 0..4 {
                pixel[channel] = mix(pixel[channel], sample[channel], weight);
            }
        }
        self.commit(
            image,
            self.state.reference.clone(),
            self.state.geometry.clone(),
        );
        Ok(())
    }

    pub fn erase_stroke(&mut self, points: &[[f32; 2]], radius: f32, opacity: f32) -> Result<()> {
        self.mask_stroke(points, radius, opacity, false)
    }

    pub fn restore_stroke(&mut self, points: &[[f32; 2]], radius: f32, opacity: f32) -> Result<()> {
        self.mask_stroke(points, radius, opacity, true)
    }

    fn mask_stroke(
        &mut self,
        points: &[[f32; 2]],
        radius: f32,
        opacity: f32,
        restore: bool,
    ) -> Result<()> {
        let coverage = brush(self.pixels(), points, radius, opacity)?;
        let mut image = self.image().clone();
        for ((pixel, original), weight) in image
            .pixels_mut()
            .zip(self.state.reference.pixels())
            .zip(coverage)
        {
            pixel[3] = mix(pixel[3], if restore { original[0] } else { 0 }, weight);
        }
        self.commit(
            image,
            self.state.reference.clone(),
            self.state.geometry.clone(),
        );
        Ok(())
    }

    /// Combina una maschera alpha 8 bit alla trasparenza già presente.
    pub fn apply_mask(&mut self, mask: &[u8]) -> Result<()> {
        if mask.len() != self.image().width() as usize * self.image().height() as usize {
            return Err("La maschera non corrisponde alle dimensioni della foto.".into());
        }
        let mut image = self.image().clone();
        for (pixel, &alpha) in image.pixels_mut().zip(mask) {
            pixel[3] = ((u16::from(pixel[3]) * u16::from(alpha) + 127) / 255) as u8;
        }
        self.commit(
            image,
            self.state.reference.clone(),
            self.state.geometry.clone(),
        );
        Ok(())
    }

    pub fn snapshot(&self) -> SavedEditor {
        SavedEditor {
            original_pixels: self.original_pixels(),
            original_rgba: self.original.as_raw().clone(),
            current_pixels: self.pixels(),
            current_rgba: self.image().as_raw().clone(),
            geometry: self.state.geometry.clone(),
        }
    }

    pub fn from_snapshot(saved: SavedEditor) -> Result<Self> {
        validate_pixels(saved.original_pixels)?;
        validate_pixels(saved.current_pixels)?;
        if saved.original_rgba.len()
            != saved.original_pixels[0] as usize * saved.original_pixels[1] as usize * 4
            || saved.current_rgba.len()
                != saved.current_pixels[0] as usize * saved.current_pixels[1] as usize * 4
        {
            return Err(
                "Il buffer della bozza fotografica non corrisponde alle dimensioni dichiarate."
                    .into(),
            );
        }
        if saved.geometry.len() > MAX_GEOMETRY_STEPS {
            return Err("Bozza fotografica con troppe trasformazioni.".into());
        }
        let original = RgbaImage::from_raw(
            saved.original_pixels[0],
            saved.original_pixels[1],
            saved.original_rgba,
        )
        .ok_or("Pixel originali della bozza fotografica non validi.")?;
        let current = RgbaImage::from_raw(
            saved.current_pixels[0],
            saved.current_pixels[1],
            saved.current_rgba,
        )
        .ok_or("Pixel modificati della bozza fotografica non validi.")?;
        let mut reference = GrayImage::from_fn(original.width(), original.height(), |x, y| {
            Luma([original.get_pixel(x, y)[3]])
        });
        for operation in &saved.geometry {
            reference = match *operation {
                Geometry::Crop(area) => {
                    validate_crop(reference.dimensions(), area)?;
                    imageops::crop_imm(&reference, area[0], area[1], area[2], area[3]).to_image()
                }
                Geometry::Clockwise => imageops::rotate90(&reference),
            };
        }
        if reference.dimensions() != current.dimensions() {
            return Err("Le trasformazioni della bozza non corrispondono ai pixel.".into());
        }
        let mut editor = Self::new(original)?;
        let original_alpha = editor.state.reference.clone();
        editor.state = State {
            hash: digest(&current),
            image: Arc::new(current),
            reference: Arc::new(reference),
            geometry: saved.geometry,
        };
        // The baseline remains one useful Undo after update/relaunch; the
        // complete local stroke history is deliberately not serialized.
        if editor.changed() {
            editor.undo.push(State {
                image: editor.original.clone(),
                reference: original_alpha,
                geometry: Vec::new(),
                hash: editor.original_hash,
            });
        }
        Ok(editor)
    }
}

fn geometry_equal(a: &[Geometry], b: &[Geometry]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| match (a, b) {
            (Geometry::Crop(a), Geometry::Crop(b)) => a == b,
            (Geometry::Clockwise, Geometry::Clockwise) => true,
            _ => false,
        })
}

fn mix(a: u8, b: u8, weight: u8) -> u8 {
    ((u32::from(a) * u32::from(255 - weight) + u32::from(b) * u32::from(weight) + 127) / 255) as u8
}

fn brush(
    [width, height]: [u32; 2],
    points: &[[f32; 2]],
    radius: f32,
    opacity: f32,
) -> Result<Vec<u8>> {
    if !radius.is_finite()
        || !(0.25..=4096.).contains(&radius)
        || !opacity.is_finite()
        || !(0.0..=1.0).contains(&opacity)
        || points.len() > 16_384
        || points
            .iter()
            .flatten()
            .any(|n| !n.is_finite() || n.abs() > 1_000_000.)
    {
        return Err("Tratto o dimensioni del pennello non validi.".into());
    }
    let mut mask = vec![0u8; width as usize * height as usize];
    if opacity == 0. || points.is_empty() {
        return Ok(mask);
    }
    let mut work = 0u64;
    let mut stamp = |point: [f32; 2]| -> Result<()> {
        let left = (point[0] - radius).floor().clamp(0., width as f32) as u32;
        let right = (point[0] + radius).ceil().clamp(0., width as f32) as u32;
        let top = (point[1] - radius).floor().clamp(0., height as f32) as u32;
        let bottom = (point[1] + radius).ceil().clamp(0., height as f32) as u32;
        work += u64::from(right - left) * u64::from(bottom - top);
        if work > 300_000_000 {
            return Err("Tratto troppo esteso: dividilo in passaggi più brevi.".into());
        }
        for y in top..bottom {
            for x in left..right {
                let distance =
                    (x as f32 + 0.5 - point[0]).hypot(y as f32 + 0.5 - point[1]) / radius;
                let coverage = ((1. - distance) / 0.4).clamp(0., 1.) * opacity;
                let value = (coverage * 255.).round() as u8;
                let pixel = &mut mask[(y * width + x) as usize];
                *pixel = (*pixel).max(value);
            }
        }
        Ok(())
    };
    stamp(points[0])?;
    let spacing = (radius * 0.3).max(0.5);
    for pair in points.windows(2) {
        let count = ((pair[1][0] - pair[0][0]).hypot(pair[1][1] - pair[0][1]) / spacing)
            .ceil()
            .max(1.) as u32;
        if count > 100_000 {
            return Err("Tratto troppo lungo.".into());
        }
        for n in 1..=count {
            let t = n as f32 / count as f32;
            stamp([
                pair[0][0] + (pair[1][0] - pair[0][0]) * t,
                pair[0][1] + (pair[1][1] - pair[0][1]) * t,
            ])?;
        }
    }
    Ok(mask)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn sample() -> RgbaImage {
        RgbaImage::from_fn(12, 8, |x, y| {
            Rgba([
                (x * 19) as u8,
                (y * 29) as u8,
                71,
                if x == 0 { 0 } else { 192 },
            ])
        })
    }

    #[test]
    fn crop_rotate_preserve_pixels_placement_and_undo() -> Result<()> {
        let original = sample();
        let mut editor = Editor::new(original.clone())?;
        editor.crop([2, 1, 6, 4])?;
        assert_eq!(editor.pixels(), [6, 4]);
        assert_eq!(editor.image().get_pixel(0, 0), original.get_pixel(2, 1));
        assert_eq!(
            editor.placement([120., 0., 0., 80., 30., 50.])?,
            [60., 0., 0., 40., 50., 80.]
        );
        editor.rotate_clockwise()?;
        assert_eq!(editor.pixels(), [4, 6]);
        assert_eq!(editor.image().get_pixel(3, 0), original.get_pixel(2, 1));
        assert_eq!(
            editor.placement([120., 0., 0., 80., 30., 50.])?,
            [40., 0., 0., 60., 60., 70.]
        );
        assert!(editor.undo());
        assert_eq!(editor.pixels(), [6, 4]);
        assert!(editor.undo());
        assert_eq!(editor.image(), &original);
        assert!(!editor.changed());
        assert!(editor.redo());
        assert!(editor.geometry_changed());
        let before = editor.image().clone();
        assert!(editor.crop([u32::MAX, 0, 2, 2]).is_err());
        assert_eq!(editor.image(), &before);
        Ok(())
    }

    #[test]
    fn clone_is_one_frozen_stroke_and_mask_restore_keeps_rgb() -> Result<()> {
        let mut editor = Editor::new(sample())?;
        editor.clone_stroke([2.5, 2.5], &[[6.5, 2.5], [8.5, 2.5]], 1., 1.)?;
        assert_eq!(editor.image().get_pixel(8, 2), &Rgba([76, 58, 71, 192]));
        let cloned = editor.image().clone();
        assert!(editor.undo());
        assert_eq!(editor.image(), &sample());
        assert!(editor.redo());
        editor.erase_stroke(&[[8.5, 2.5]], 1., 1.)?;
        assert_eq!(editor.image().get_pixel(8, 2)[3], 0);
        editor.restore_stroke(&[[8.5, 2.5]], 1., 1.)?;
        assert_eq!(editor.image(), &cloned);
        editor.apply_mask(&[128; 12 * 8])?;
        assert_eq!(editor.image().get_pixel(8, 2)[3], 96);
        assert_eq!(editor.image().get_pixel(8, 2)[0], 76);
        let before = editor.image().clone();
        assert!(editor.apply_mask(&[0]).is_err());
        assert_eq!(editor.image(), &before);
        Ok(())
    }

    #[test]
    fn saved_draft_validates_geometry_and_restores_mask_after_rotation() -> Result<()> {
        let mut editor = Editor::new(sample())?;
        editor.crop([0, 0, 6, 4])?;
        editor.rotate_clockwise()?;
        editor.erase_stroke(&[[2.5, 2.5]], 1., 1.)?;
        let data = serde_json::to_vec(&editor.snapshot())?;
        let mut restored = Editor::from_snapshot(serde_json::from_slice(&data)?)?;
        assert_eq!(restored.image(), editor.image());
        restored.restore_stroke(&[[2.5, 2.5]], 1., 1.)?;
        assert_eq!(restored.image().get_pixel(2, 2)[3], 192);
        let mut bad = editor.snapshot();
        bad.current_pixels = [1, 1];
        assert!(Editor::from_snapshot(bad).is_err());
        let mut bad = editor.snapshot();
        bad.geometry.push(Geometry::Crop([1000, 0, 1, 1]));
        assert!(Editor::from_snapshot(bad).is_err());
        let mut bad = editor.snapshot();
        bad.current_rgba.push(0);
        assert!(Editor::from_snapshot(bad).is_err());
        Ok(())
    }

    #[test]
    fn history_and_noop_strokes_are_bounded() -> Result<()> {
        let mut editor = Editor::new(sample())?;
        editor.crop([0, 0, 12, 8])?;
        editor.apply_mask(&[255; 12 * 8])?;
        assert!(!editor.changed());
        assert!(!editor.can_undo());
        for _ in 0..4 {
            editor.rotate_clockwise()?;
        }
        assert!(!editor.changed());
        assert!(editor.state.geometry.is_empty());
        for n in 0..50 {
            editor.apply_mask(&[254 - n; 12 * 8])?;
        }
        assert!(editor.undo.len() <= MAX_HISTORY_STEPS);
        assert!(
            editor
                .undo
                .iter()
                .map(|s| s.image.as_raw().len() + s.reference.as_raw().len())
                .sum::<usize>()
                <= MAX_HISTORY_BYTES
        );
        assert!(editor.erase_stroke(&[[f32::NAN, 1.]], 1., 1.).is_err());
        Ok(())
    }
}
