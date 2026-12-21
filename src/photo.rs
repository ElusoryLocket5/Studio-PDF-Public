//! Editor raster locale. Le coordinate sono pixel con origine in alto a sinistra.
//! Il PDF viene modificato soltanto quando il chiamante applica l'immagine finale.
mod cleanup;
#[cfg(all(target_os = "macos", feature = "desktop"))]
pub mod metal;
use crate::Result;
pub use cleanup::{Scan, ScanMode};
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
    Warp(Corners),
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

    pub fn original_image(&self) -> &RgbaImage {
        &self.original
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
        self.trim_history(false);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo.pop() else {
            return false;
        };
        self.undo.push(std::mem::replace(&mut self.state, next));
        self.trim_history(true);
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
        self.replace(state);
    }

    fn replace(&mut self, state: State) {
        self.undo.push(std::mem::replace(&mut self.state, state));
        self.redo.clear();
        self.trim_history(false);
    }

    fn trim_history(&mut self, prefer_undo: bool) {
        // Count shared references conservatively. After reset or crop, moving
        // a larger frame to Redo can increase the combined history size.
        let cost = |state: &State| state.image.as_raw().len() + state.reference.as_raw().len();
        let mut bytes: usize = self.undo.iter().chain(&self.redo).map(cost).sum();
        while self.undo.len() + self.redo.len() > MAX_HISTORY_STEPS || bytes > MAX_HISTORY_BYTES {
            let from = if self.redo.is_empty() || (!prefer_undo && !self.undo.is_empty()) {
                &mut self.undo
            } else {
                &mut self.redo
            };
            bytes -= cost(&from.remove(0));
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
                Geometry::Warp(_) => {}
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
        let Some(coverage) = brush(self.pixels(), points, radius, opacity)? else {
            return Ok(());
        };
        let delta = [source[0] - points[0][0], source[1] - points[0][1]];
        let mut image = self.image().clone();
        for (x, y, weight) in coverage.active() {
            let pixel = image.get_pixel_mut(x, y);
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
        let Some(coverage) = brush(self.pixels(), points, radius, opacity)? else {
            return Ok(());
        };
        let mut image = self.image().clone();
        for (x, y, weight) in coverage.active() {
            let pixel = image.get_pixel_mut(x, y);
            let alpha = if restore {
                self.state.reference.get_pixel(x, y)[0]
            } else {
                0
            };
            pixel[3] = mix(pixel[3], alpha, weight);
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
                Geometry::Warp(points) => Warp::new(points)?.reference(&reference),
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
            (Geometry::Warp(a), Geometry::Warp(b)) => a == b,
            _ => false,
        })
}

fn mix(a: u8, b: u8, weight: u8) -> u8 {
    ((u32::from(a) * u32::from(255 - weight) + u32::from(b) * u32::from(weight) + 127) / 255) as u8
}

/// La maschera occupa solo il rettangolo toccato dal pennello. Anche sulle
/// foto grandi un ritocco puntuale resta una piccola allocazione temporanea.
struct PaintRegion {
    x: u32,
    y: u32,
    mask: GrayImage,
}
impl PaintRegion {
    fn active(&self) -> impl Iterator<Item = (u32, u32, u8)> + '_ {
        self.mask
            .enumerate_pixels()
            .filter_map(|(x, y, p)| (p[0] != 0).then_some((x + self.x, y + self.y, p[0])))
    }

    fn weight(&self, x: u32, y: u32) -> u8 {
        self.mask
            .get_pixel_checked(x.wrapping_sub(self.x), y.wrapping_sub(self.y))
            .map_or(0, |p| p[0])
    }
}

/// Aggiunge un segmento all'anteprima, in coordinate pixel della maschera.
/// Riutilizzare la stessa maschera per tutta la pennellata, inizialmente a zero.
/// Il primo punto (o il singolo clic) si disegna con `from == to`.
pub fn paint_brush_segment(
    mask: &mut GrayImage,
    from: [f32; 2],
    to: [f32; 2],
    radius: f32,
    opacity: f32,
) -> Result<()> {
    validate_pixels([mask.width(), mask.height()])?;
    if !radius.is_finite()
        || radius <= 0.
        || radius > 1_000_000.
        || !(0.0..=1.0).contains(&opacity)
        || [from, to]
            .iter()
            .flatten()
            .any(|n| !n.is_finite() || n.abs() > 1_000_000.)
    {
        return Err("Tratto o dimensioni del pennello non validi.".into());
    }
    raster_segment(
        mask,
        from.map(f64::from),
        to.map(f64::from),
        radius.into(),
        opacity.into(),
        &mut 0,
    )
}

// Distanza dal segmento continuo, con estremità tonde. Ogni pixel riceve
// la massima copertura di un unico gesto, anche se il puntatore torna su
// se stesso. Il calcolo è condiviso dall'anteprima e dal ritocco applicato.
fn raster_segment(
    mask: &mut GrayImage,
    [ax, ay]: [f64; 2],
    [bx, by]: [f64; 2],
    radius: f64,
    opacity: f64,
    work: &mut u64,
) -> Result<()> {
    let (width, height) = mask.dimensions();
    let (dx, dy) = (bx - ax, by - ay);
    let len2 = dx * dx + dy * dy;
    let top = ((ay.min(by) - radius).floor() as u32).min(height);
    let bottom = ((ay.max(by) + radius).ceil() as u32).min(height);
    let peak = (255. * opacity).round() as u8;
    let r2 = radius * radius;
    for y in top..bottom {
        let vy = f64::from(y) + 0.5 - ay;
        // Per una diagonale lunga visitiamo solo una striscia per riga:
        // i punti del segmento a distanza verticale <= r, più r ai lati.
        let (x0, x1) = if dy == 0. {
            (ax, bx)
        } else {
            let x = |v: f64| ax + dx * (v / dy).clamp(0., 1.);
            (x(vy - radius), x(vy + radius))
        };
        let left = ((x0.min(x1) - radius).floor() as u32).min(width);
        let right = ((x0.max(x1) + radius).ceil() as u32).min(width);
        *work += u64::from(right - left);
        if *work > 300_000_000 {
            return Err("Tratto troppo esteso. Dividilo in passaggi più brevi.".into());
        }
        for x in left..right {
            let value = &mut mask.get_pixel_mut(x, y)[0];
            if *value >= peak {
                continue;
            }
            let vx = f64::from(x) + 0.5 - ax;
            let dot = vx * dx + vy * dy;
            let distance2 = if dot <= 0. {
                vx * vx + vy * vy
            } else if dot >= len2 {
                (vx - dx).powi(2) + (vy - dy).powi(2)
            } else {
                (vx * dy - vy * dx).powi(2) / len2
            };
            if distance2 <= 0.36 * r2 {
                *value = peak;
            } else if distance2 < r2 {
                let feather = (1. - distance2.sqrt() / radius) / 0.4;
                *value = (*value).max((feather * opacity * 255.).round() as u8);
            }
        }
    }
    Ok(())
}

fn brush(
    [width, height]: [u32; 2],
    points: &[[f32; 2]],
    radius: f32,
    opacity: f32,
) -> Result<Option<PaintRegion>> {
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
    if opacity == 0. || points.is_empty() {
        return Ok(None);
    }
    let extent = |axis: usize, limit: u32| {
        let min = points.iter().map(|p| p[axis]).fold(f32::INFINITY, f32::min);
        let max = points
            .iter()
            .map(|p| p[axis])
            .fold(f32::NEG_INFINITY, f32::max);
        (
            ((min - radius).floor() as u32).min(limit),
            ((max + radius).ceil() as u32).min(limit),
        )
    };
    let (xmin, xmax) = extent(0, width);
    let (ymin, ymax) = extent(1, height);
    if xmin >= xmax || ymin >= ymax {
        return Ok(None);
    }
    let mut mask = GrayImage::new(xmax - xmin, ymax - ymin);
    let mut work = 0u64;
    let local = |point: [f32; 2]| {
        [
            f64::from(point[0]) - f64::from(xmin),
            f64::from(point[1]) - f64::from(ymin),
        ]
    };
    let mut from = local(points[0]);
    for (i, &point) in points.iter().enumerate() {
        let to = local(point);
        if i == 0 || from != to {
            raster_segment(
                &mut mask,
                from,
                to,
                radius.into(),
                opacity.into(),
                &mut work,
            )?;
            from = to;
        }
    }
    Ok(mask
        .as_raw()
        .iter()
        .any(|v| *v != 0)
        .then_some(PaintRegion {
            x: xmin,
            y: ymin,
            mask,
        }))
}

/// Regolazioni combinate in un'unica revisione e su un solo buffer d'uscita.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Adjustments {
    pub brightness: f32,
    pub contrast: f32,
    pub saturation: f32,
    pub exposure: f32,
    pub sharpness: f32,
    pub denoise: f32,
    pub opacity: f32,
}

impl Default for Adjustments {
    fn default() -> Self {
        Self {
            brightness: 0.,
            contrast: 0.,
            saturation: 0.,
            exposure: 0.,
            sharpness: 0.,
            denoise: 0.,
            opacity: 100.,
        }
    }
}

impl Adjustments {
    pub fn apply(self, src: &RgbaImage) -> Result<RgbaImage> {
        validate_image(src)?;
        if !(-3.0..=3.0).contains(&self.exposure)
            || [self.brightness, self.contrast, self.saturation]
                .iter()
                .any(|v| !(-100.0..=100.0).contains(v))
            || [self.sharpness, self.denoise, self.opacity]
                .iter()
                .any(|v| !(0.0..=100.0).contains(v))
        {
            return Err("Regolazioni fuori intervallo.".into());
        }
        #[cfg(all(target_os = "macos", feature = "desktop"))]
        if let Some(adjusted) = metal::try_adjust(self, src) {
            return Ok(adjusted);
        }
        Ok(self.apply_cpu(src))
    }

    fn apply_cpu(self, src: &RgbaImage) -> RgbaImage {
        let exposure = 2_f32.powf(self.exposure);
        let contrast = 1. + self.contrast * 0.01;
        let saturation = 1. + self.saturation * 0.01;
        let offset = self.brightness * 1.275 + 127.5 * (1. - contrast);
        let (w, h) = src.dimensions();
        RgbaImage::from_fn(w, h, |x, y| {
            let mut px = *src.get_pixel(x, y);
            if px[3] == 0 {
                return px;
            }
            let mut rgb = [px[0] as f32, px[1] as f32, px[2] as f32];
            if self.denoise > 0. || self.sharpness > 0. {
                // Il filtro antirumore attenua differenze piccole e conserva i bordi.
                // I pixel trasparenti non contaminano i colori adiacenti.
                let mut blur = [0.; 3];
                let mut smoothed = [0.; 3];
                let (mut count, mut weight) = (0., 0.);
                for yy in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                    for xx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                        let p = src.get_pixel(xx, yy);
                        let a = p[3] as f32;
                        let delta = (0..3).map(|k| (rgb[k] - p[k] as f32).powi(2)).sum::<f32>();
                        let t = a / (1. + delta / 3600.);
                        for k in 0..3 {
                            blur[k] += p[k] as f32 * a;
                            smoothed[k] += p[k] as f32 * t;
                        }
                        count += a;
                        weight += t;
                    }
                }
                for k in 0..3 {
                    rgb[k] += (smoothed[k] / weight - rgb[k]) * self.denoise * 0.01;
                    rgb[k] += (rgb[k] - blur[k] / count) * self.sharpness * 0.02;
                }
            }
            let gray = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
            for k in 0..3 {
                let v = gray + (rgb[k] - gray) * saturation;
                px[k] = (v * exposure * contrast + offset).round() as u8;
            }
            px[3] = (px[3] as f32 * self.opacity * 0.01).round() as u8;
            px
        })
    }
}

/// Vertici in senso orario, a partire dall'angolo superiore sinistro.
pub type Corners = [[f32; 2]; 4];
pub const FRAME: Corners = [[0., 0.], [1., 0.], [1., 1.], [0., 1.]];

/// Mappa inversa da un fotogramma rettangolare ai quattro angoli del foglio.
/// Si campiona il colore premoltiplicato per evitare aloni attorno al soggetto.
struct Warp([f32; 8]);

impl Warp {
    fn new(points: Corners) -> Result<Self> {
        if points.iter().flatten().any(|v| !(0.0..=1.0).contains(v)) {
            return Err("Posiziona gli angoli dentro la foto.".into());
        }
        for i in 0..4 {
            let [ax, ay] = points[i];
            let [bx, by] = points[(i + 1) % 4];
            let [cx, cy] = points[(i + 2) % 4];
            if (bx - ax) * (cy - ay) - (by - ay) * (cx - ax) < 0.0001 {
                return Err(
                    "I quattro angoli del documento devono essere distinti e non incrociarsi."
                        .into(),
                );
            }
        }
        let [[x0, y0], [x1, y1], [x2, y2], [x3, y3]] = points;
        let (a, b, c, d) = (x1 - x2, x3 - x2, y1 - y2, y3 - y2);
        let (sx, sy) = (x0 - x1 + x2 - x3, y0 - y1 + y2 - y3);
        let det = a * d - b * c;
        let (g, h) = ((sx * d - sy * b) / det, (a * sy - c * sx) / det);
        if [1. + g, 1. + h, 1. + g + h]
            .iter()
            .any(|v| !v.is_finite() || *v < 0.00001)
        {
            return Err("Prospettiva eccessiva. Avvicina i vertici al bordo.".into());
        }
        Ok(Self([
            x1 * (1. + g) - x0,
            x3 * (1. + h) - x0,
            x0,
            y1 * (1. + g) - y0,
            y3 * (1. + h) - y0,
            y0,
            g,
            h,
        ]))
    }

    fn sample(&self, w: u32, h: u32, x: u32, y: u32) -> [(u32, u32, f32); 4] {
        let [a, b, c, d, e, f, g, k] = self.0;
        let (u, v) = ((x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32);
        let z = 1. / (1. + u * g + v * k);
        let xx = ((a * u + b * v + c) * z * w as f32 - 0.5).clamp(0., (w - 1) as f32);
        let yy = ((d * u + e * v + f) * z * h as f32 - 0.5).clamp(0., (h - 1) as f32);
        let (x0, y0) = (xx as u32, yy as u32);
        let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
        let (p, q) = (xx - x0 as f32, yy - y0 as f32);
        [
            (x0, y0, (1. - p) * (1. - q)),
            (x1, y0, p * (1. - q)),
            (x0, y1, (1. - p) * q),
            (x1, y1, p * q),
        ]
    }

    fn reference(&self, src: &GrayImage) -> GrayImage {
        let (w, h) = src.dimensions();
        GrayImage::from_fn(w, h, |x, y| {
            let alpha = self
                .sample(w, h, x, y)
                .iter()
                .map(|&(xx, yy, t)| src.get_pixel(xx, yy)[0] as f32 * t)
                .sum::<f32>();
            Luma([alpha.round() as u8])
        })
    }

    fn image(&self, src: &RgbaImage) -> RgbaImage {
        let (w, h) = src.dimensions();
        RgbaImage::from_fn(w, h, |x, y| {
            let mut rgb = [0.; 3];
            let mut alpha = 0.;
            let mut raw = [0.; 3];
            for (xx, yy, t) in self.sample(w, h, x, y) {
                let px = src.get_pixel(xx, yy);
                let a = px[3] as f32 * t;
                alpha += a;
                for k in 0..3 {
                    rgb[k] += px[k] as f32 * a;
                    raw[k] += px[k] as f32 * t;
                }
            }
            let mut out = image::Rgba([0, 0, 0, alpha.round() as u8]);
            for k in 0..3 {
                out[k] = if alpha > 0. { rgb[k] / alpha } else { raw[k] }.round() as u8;
            }
            out
        })
    }
}

/// Anteprima a risoluzione limitata, senza cronologia o maschera di recupero.
pub fn preview_rectification(src: &RgbaImage, points: Corners) -> Result<RgbaImage> {
    validate_image(src)?;
    Ok(Warp::new(points)?.image(src))
}

/// Calcola il campo interno più grande con le proporzioni iniziali.
pub fn level_frame([w, h]: [u32; 2], degrees: f32) -> Result<Corners> {
    validate_pixels([w, h])?;
    if !(-15.0..=15.0).contains(&degrees) {
        return Err("Scegli una correzione fra −15° e 15°.".into());
    }
    let (sin, cos) = (-degrees.to_radians()).sin_cos();
    let ratio = w as f32 / h as f32;
    let scale = 1. / (cos + sin.abs() * ratio.max(1. / ratio));
    Ok(FRAME.map(|[x, y]| {
        let (x, y) = (x - 0.5, y - 0.5);
        [
            (0.5 + (cos * x - sin * y / ratio) * scale).clamp(0., 1.),
            (0.5 + (sin * x * ratio + cos * y) * scale).clamp(0., 1.),
        ]
    }))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Soften,
    Shrink,
    Grow,
}

impl Editor {
    pub fn reset(&mut self) {
        if !self.changed() {
            return;
        }
        let reference =
            GrayImage::from_fn(self.original.width(), self.original.height(), |x, y| {
                Luma([self.original.get_pixel(x, y)[3]])
            });
        self.replace(State {
            image: self.original.clone(),
            hash: self.original_hash,
            reference: Arc::new(reference),
            geometry: Vec::new(),
        });
    }

    pub fn adjust(&mut self, values: Adjustments) -> Result<()> {
        if values != Adjustments::default() {
            self.commit(
                values.apply(self.image())?,
                self.state.reference.clone(),
                self.state.geometry.clone(),
            );
        }
        Ok(())
    }

    pub fn rectify(&mut self, points: Corners) -> Result<()> {
        if points == FRAME {
            return Ok(());
        }
        if self.state.geometry.len() >= MAX_GEOMETRY_STEPS {
            return Err("Troppe trasformazioni nella stessa sessione fotografica.".into());
        }
        let transform = Warp::new(points)?;
        let mut geometry = self.state.geometry.clone();
        geometry.push(Geometry::Warp(points));
        self.commit(
            transform.image(self.image()),
            Arc::new(transform.reference(&self.state.reference)),
            geometry,
        );
        Ok(())
    }

    /// Interpolazione dai primi bordi non coperti, senza leggere dal risultato.
    /// Il tratto richiede soltanto la maschera alpha e due indici per colonna.
    pub fn heal_stroke(&mut self, points: &[[f32; 2]], radius: f32, opacity: f32) -> Result<()> {
        let [w, h] = self.pixels();
        let Some(coverage) = brush([w, h], points, radius, opacity)? else {
            return Ok(());
        };
        let src = self.image();
        let mut output = src.clone();
        // Transparent pixels are real boundaries. Looking past them can
        // pull an unrelated letter or object into an isolated cutout.
        let free = |x: u32, y: u32| coverage.weight(x, y) == 0;
        let xs = coverage.x..coverage.x + coverage.mask.width();
        let mut above: Vec<_> = xs
            .clone()
            .map(|x| (0..coverage.y).rev().find(|&y| free(x, y)))
            .collect();
        let mut below = vec![0; xs.len()];
        let mut filled = false;
        let mut touched = false;
        for y in coverage.y..coverage.y + coverage.mask.height() {
            let mut left = (0..coverage.x).rev().find(|&x| free(x, y));
            let mut right = 0;
            for (ix, x) in xs.clone().enumerate() {
                if free(x, y) {
                    above[ix] = Some(y);
                    left = Some(x);
                    continue;
                }
                let intensity = coverage.weight(x, y);
                if intensity == 0 || src.get_pixel(x, y)[3] == 0 {
                    continue;
                }
                touched = true;
                right = right.max(x + 1);
                while right < w && !free(right, y) {
                    right += 1;
                }
                below[ix] = below[ix].max(y + 1);
                while below[ix] < h && !free(x, below[ix]) {
                    below[ix] += 1;
                }
                let mut color = [0.; 3];
                let mut sum = 0.;
                let mut transparent = 0;
                let mut visible = 0;
                for (xx, yy) in [
                    (left.unwrap_or(w), y),
                    (right, y),
                    (x, above[ix].unwrap_or(h)),
                    (x, below[ix]),
                ] {
                    if xx >= w || yy >= h {
                        continue;
                    }
                    let sample = src.get_pixel(xx, yy);
                    if sample[3] == 0 {
                        transparent += 1;
                        continue;
                    }
                    visible += 1;
                    let weight = sample[3] as f32 / (xx.abs_diff(x) + yy.abs_diff(y)) as f32;
                    sum += weight;
                    for k in 0..3 {
                        color[k] += sample[k] as f32 * weight;
                    }
                }
                if transparent > 0 && transparent >= visible {
                    // Preserve RGB for "Ripristina bordi". Only the stroke
                    // can reduce alpha, never fill previously clear pixels.
                    let pixel = output.get_pixel_mut(x, y);
                    pixel[3] = mix(pixel[3], 0, intensity);
                    filled = true;
                } else if sum > 0. {
                    filled = true;
                    let pixel = output.get_pixel_mut(x, y);
                    for k in 0..3 {
                        pixel[k] = mix(pixel[k], (color[k] / sum).round() as u8, intensity);
                    }
                }
            }
        }
        if !touched {
            return Ok(());
        }
        if !filled {
            // A brush wider than the whole cutout leaves no external samples.
            if src.pixels().any(|p| p[3] == 0) {
                for (x, y, weight) in coverage.active() {
                    let pixel = output.get_pixel_mut(x, y);
                    pixel[3] = mix(pixel[3], 0, weight);
                }
            } else {
                return Err("Lascia una zona visibile attorno al difetto per ricostruirlo.".into());
            }
        }
        self.commit(
            output,
            self.state.reference.clone(),
            self.state.geometry.clone(),
        );
        Ok(())
    }

    /// Un passaggio lungo il bordo, senza dipingere fuori dalla maschera di origine.
    pub fn refine(&mut self, edge: Edge) {
        let src = self.image();
        let (w, h) = src.dimensions();
        let result = RgbaImage::from_fn(w, h, |x, y| {
            let mut p = *src.get_pixel(x, y);
            let mut acc = 0u32;
            let mut count = 0;
            let mut lo = 255;
            let mut hi = 0;
            for yy in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                for xx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                    let a = src.get_pixel(xx, yy)[3];
                    acc += a as u32;
                    count += 1;
                    lo = lo.min(a);
                    hi = hi.max(a);
                }
            }
            p[3] = match edge {
                Edge::Soften => ((acc + count / 2) / count) as u8,
                Edge::Shrink => lo,
                Edge::Grow => hi,
            }
            .min(self.state.reference.get_pixel(x, y)[0]);
            p
        });
        self.commit(
            result,
            self.state.reference.clone(),
            self.state.geometry.clone(),
        );
    }
}

/// Angolo correttivo suggerito dalla concentrazione dei bordi orizzontali.
/// Campionamento limitato, nessuna elaborazione sul documento originale.
pub fn suggested_level(image: &RgbaImage) -> Option<f32> {
    let (w, h) = image.dimensions();
    if w < 24 || h < 16 || validate_image(image).is_err() {
        return None;
    }
    let mut votes = vec![0f32; (h + w) as usize + 4];
    let mut points = Vec::new();
    let step_x = w.div_ceil(240) as usize;
    let step_y = h.div_ceil(200) as usize;
    let gray = |x, y| {
        let [r, g, b, a] = image.get_pixel(x, y).0;
        (r as f32 * 0.2126 + g as f32 * 0.7152 + b as f32 * 0.0722) * a as f32 / 255.
    };
    for y in (1..h - 1).step_by(step_y) {
        for x in (1..w - 1).step_by(step_x) {
            let dy = (gray(x, y + 1) - gray(x, y - 1)).abs();
            let dx = (gray(x + 1, y) - gray(x - 1, y)).abs();
            if dy > 32. && dy > dx * 1.35 {
                points.push((x as f32 - w as f32 / 2., y as f32 + w as f32 / 2., dy));
            }
        }
    }
    if points.len() < 16 {
        return None;
    }
    let score = |angle: f32, bins: &mut [f32]| {
        bins.fill(0.);
        let slope = angle.to_radians().tan();
        for &(x, y, weight) in &points {
            let pos = y + slope * x;
            let index = pos as usize;
            let fract = pos - index as f32;
            bins[index] += weight * (1. - fract);
            bins[index + 1] += weight * fract;
        }
        bins.iter().map(|count| count * count).sum::<f32>()
    };
    let mut best = 0.;
    let mut peak = 0.;
    let mut average = 0.;
    for i in -30..=30 {
        let angle = i as f32 * 0.5;
        let energy = score(angle, &mut votes);
        average += energy / 61.;
        if energy > peak {
            peak = energy;
            best = angle;
        }
    }
    if peak < average * 1.45 {
        return None;
    }
    let coarse = best;
    for i in -4..=4 {
        let angle = (coarse + i as f32 * 0.1).clamp(-15., 15.);
        let energy = score(angle, &mut votes);
        if energy > peak {
            peak = energy;
            best = angle;
        }
    }
    Some(best)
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

    #[test]
    fn remove_isolated_mark_on_alpha_keeps_neighbour_and_empty_pixels() -> Result<()> {
        let logo = RgbaImage::from_fn(64, 34, |x, y| {
            if (9..=15).contains(&x) && (12..=18).contains(&y) {
                Rgba([255, 142, 5, if x == 9 { 128 } else { 255 }])
            } else if (24..=40).contains(&x) && (4..=26).contains(&y) {
                Rgba([82, 109, 124, 255])
            } else {
                Rgba([47, 150, 73, 0])
            }
        });
        let mut editor = Editor::new(logo.clone())?;
        editor.heal_stroke(&[[12.5, 15.5]], 9., 1.)?;
        for (x, y, before) in logo.enumerate_pixels() {
            let after = editor.image().get_pixel(x, y);
            if (9..=15).contains(&x) && (12..=18).contains(&y) {
                assert_eq!(after[3], 0);
            } else {
                assert_eq!(after, before);
            }
        }
        editor.heal_stroke(&[[12.5, 15.5]], 9., 1.)?;
        assert!(editor.undo());
        assert_eq!(editor.image(), &logo);
        editor.heal_stroke(&[[12.5, 15.5]], 9., 0.5)?;
        assert!((126..=128).contains(&editor.image().get_pixel(12, 15)[3]));
        editor.restore_stroke(&[[12.5, 15.5]], 9., 1.)?;
        assert_eq!(editor.image(), &logo);
        Ok(())
    }

    #[test]
    fn remove_handles_a_cutout_smaller_than_the_brush_and_a_defect_inside_opaque_art() -> Result<()>
    {
        let mut editor = Editor::new(RgbaImage::from_fn(32, 32, |x, y| {
            if x == 0 || y == 0 {
                Rgba([0, 0, 0, 0])
            } else if x == 16 && y == 16 {
                Rgba([200, 1, 0, 255])
            } else {
                Rgba([0, 82, 122, 255])
            }
        }))?;
        editor.heal_stroke(&[[16.5, 16.5]], 4., 1.)?;
        assert_eq!(*editor.image().get_pixel(16, 16), Rgba([0, 82, 122, 255]));
        editor.heal_stroke(&[[16.5, 16.5]], 60., 1.)?;
        assert!(editor.image().pixels().all(|p| p[3] == 0));
        Ok(())
    }

    #[test]
    fn removal_reconstructs_gradient_locally_and_never_uses_covered_pixels() -> Result<()> {
        let gradient = RgbaImage::from_fn(81, 51, |x, y| {
            Rgba([(2 * x + y) as u8, x as u8, (y * 3) as u8, 173])
        });
        let mut defect = gradient.clone();
        for y in 23..=27 {
            for x in 23..=47 {
                defect.put_pixel(x, y, Rgba([255, 0, 234, 173]));
            }
        }
        let mut editor = Editor::new(defect.clone())?;
        editor.heal_stroke(&[[23.5, 25.5], [47.5, 25.5]], 6., 1.)?;
        assert_eq!(editor.image(), &gradient);
        assert!(editor.undo());
        assert_eq!(editor.image(), &defect);
        assert!(editor.heal_stroke(&[[40., 25.]], 100., 1.).is_err());
        assert!(!editor.changed());
        assert!(editor.heal_stroke(&[[f32::NAN, 0.]], 2., 1.).is_err());
        assert!(editor.redo());
        assert_eq!(editor.image(), &gradient);
        Ok(())
    }

    #[test]
    fn photo_adjustments_are_bounded_and_keep_one_history_entry() -> Result<()> {
        let mut editor = Editor::new(sample())?;
        editor.adjust(Adjustments::default())?;
        assert!(!editor.can_undo());
        for v in [-0.1, 100.1, f32::NAN, f32::INFINITY] {
            assert!(editor
                .adjust(Adjustments {
                    opacity: v,
                    ..Default::default()
                })
                .is_err());
        }
        let base = editor.image().clone();
        let settings = Adjustments {
            brightness: 5.,
            contrast: 30.,
            saturation: -100.,
            exposure: 0.5,
            sharpness: 20.,
            denoise: 40.,
            opacity: 50.,
        };
        editor.adjust(settings)?;
        assert_eq!(editor.image(), &settings.apply(&base)?);
        let pixel = editor.image().get_pixel(7, 3);
        assert_eq!(pixel[0], pixel[1]);
        assert_eq!(pixel[0], pixel[2]);
        assert_eq!(pixel[3], 96);
        assert_eq!(editor.image().get_pixel(0, 0), base.get_pixel(0, 0));
        assert!(editor.undo());
        assert_eq!(editor.image(), &base);
        assert!(!editor.can_undo());
        assert!(editor.redo());
        assert!(!editor.geometry_changed());
        editor.crop([1, 1, 7, 5])?;
        editor.rotate_clockwise()?;
        editor.reset();
        assert_eq!(editor.image(), &base);
        assert!(!editor.changed());
        assert!(editor.undo());
        assert_eq!(editor.pixels(), [5, 7]);
        Ok(())
    }

    #[test]
    fn denoise_and_sharpen_change_detail_in_opposite_directions() -> Result<()> {
        let mut image = RgbaImage::from_pixel(5, 5, Rgba([84, 84, 84, 255]));
        image.put_pixel(2, 2, Rgba([105, 105, 105, 255]));
        let detail = |s: Adjustments| s.apply(&image).map(|p| p.get_pixel(2, 2)[0]);
        assert!(
            detail(Adjustments {
                denoise: 100.,
                ..Default::default()
            })? < 105
        );
        assert!(
            detail(Adjustments {
                sharpness: 100.,
                ..Default::default()
            })? > 105
        );
        assert_eq!(
            detail(Adjustments {
                exposure: 1.,
                ..Default::default()
            })?,
            210
        );
        Ok(())
    }

    #[test]
    fn edge_refinement_respects_alpha_and_restores_original() -> Result<()> {
        let mut editor = Editor::new(sample())?;
        editor.erase_stroke(&[[5.5, 3.5]], 1., 1.)?;
        let alpha = |e: &Editor, x| e.image().get_pixel(x, 3)[3];
        assert_eq!(alpha(&editor, 5), 0);
        editor.refine(Edge::Grow);
        assert_eq!(alpha(&editor, 5), 192);
        assert_eq!(alpha(&editor, 0), 0);
        assert!(editor.undo());
        editor.refine(Edge::Soften);
        assert!((1..192).contains(&alpha(&editor, 5)));
        assert!(editor.undo());
        editor.refine(Edge::Shrink);
        assert_eq!(alpha(&editor, 4), 0);
        editor.reset();
        assert_eq!(editor.image(), &sample());
        Ok(())
    }

    #[test]
    fn photo_geometry_rectifies_without_changing_pdf_placement() -> Result<()> {
        let mut editor = Editor::new(sample())?;
        editor.rectify(FRAME)?;
        assert!(!editor.changed() && !editor.can_undo());
        for broken in [
            [[0., 0.]; 4],
            [FRAME[1], FRAME[0], FRAME[2], FRAME[3]],
            [[f32::NAN, 0.]; 4],
        ] {
            assert!(editor.rectify(broken).is_err());
        }
        let rect = [[0.125, 0.15], [0.92, 0.04], [0.95, 0.9], [0.18, 0.98]];
        editor.rectify(rect)?;
        assert_eq!(editor.image(), &preview_rectification(&sample(), rect)?);
        let initial = [18., 4., -1., 12., 44., 81.];
        assert_eq!(editor.placement(initial)?, initial);
        assert_eq!(editor.pixels(), editor.original_pixels());
        let before = editor.image().clone();
        editor.erase_stroke(&[[4.5, 4.5]], 2., 1.)?;
        let mut restored = Editor::from_snapshot(editor.snapshot())?;
        restored.restore_stroke(&[[6., 4.]], 20., 1.)?;
        assert_eq!(restored.image(), &before);
        editor.reset();
        assert_eq!(editor.image(), &sample());
        Ok(())
    }

    #[test]
    fn automatic_level_detects_sloping_baselines_and_declines_flat_photos() -> Result<()> {
        let image = RgbaImage::from_fn(320, 180, |x, y| {
            let v = if (y as f32 - x as f32 * 6f32.to_radians().tan()).rem_euclid(21.) < 4. {
                0
            } else {
                255
            };
            Rgba([v, v, v, 255])
        });
        let angle = suggested_level(&image).expect("inclinazione rilevata");
        assert!((angle + 6.).abs() < 0.5, "angolo {angle}");
        let mut editor = Editor::new(image)?;
        editor.rectify(level_frame(editor.pixels(), angle)?)?;
        let remaining = suggested_level(editor.image()).expect("linee presenti");
        assert!(remaining.abs() < 0.5, "residuo {remaining}");
        assert_eq!(level_frame(editor.pixels(), 0.)?, FRAME);
        assert!(level_frame(editor.pixels(), 16.).is_err());
        assert_eq!(suggested_level(&RgbaImage::new(220, 380)), None);
        Ok(())
    }

    #[test]
    fn stroke_is_uniform_at_any_pointer_speed_and_never_darkens_on_retrace() -> Result<()> {
        let a = [10.5, 12.5];
        let b = [110.5, 12.5];
        let sparse = brush([121, 25], &[a, b], 10., 0.5)?.unwrap();
        let mut points: Vec<_> = (10..=110).map(|x| [x as f32 + 0.5, 12.5]).collect();
        points.extend([b, a, b]);
        let dense = brush([121, 25], &points, 10., 0.5)?.unwrap();
        assert_eq!(sparse.mask, dense.mask);
        for x in 10..=110 {
            assert_eq!(sparse.weight(x, 12), 128);
            assert_eq!(sparse.weight(x, 19), 96);
            assert_eq!(sparse.weight(x, 21), 32);
            assert_eq!(sparse.weight(x, 22), 0);
        }
        assert_eq!(sparse.weight(3, 12), sparse.weight(10, 19));
        Ok(())
    }

    #[test]
    fn preview_matches_applied_mask_on_clipped_diagonals_and_single_clicks() -> Result<()> {
        let mut preview = GrayImage::new(73, 73);
        let path = [[-50.5, 123.5], [123.5, -50.5], [123.5, -50.5]];
        for pair in path.windows(2) {
            paint_brush_segment(&mut preview, pair[0], pair[1], 3., 1.)?;
        }
        let mut editor = Editor::new(RgbaImage::from_pixel(73, 73, Rgba([2, 45, 99, 255])))?;
        editor.erase_stroke(&path, 3., 1.)?;
        for (x, y, weight) in preview.enumerate_pixels() {
            assert_eq!(
                editor.image().get_pixel(x, y).0,
                [2, 45, 99, 255 - weight[0]]
            );
            if x + y == 72 {
                assert_eq!(weight[0], 255);
            }
            if (x + y).abs_diff(72) >= 5 {
                assert_eq!(weight[0], 0);
            }
        }
        assert!(editor.undo());
        assert!(!editor.can_undo());
        let mut click = GrayImage::new(5, 5);
        paint_brush_segment(&mut click, [0.5; 2], [0.5; 2], 2., 1.)?;
        assert_eq!(click.get_pixel(0, 0)[0], 255);
        assert_eq!(click.get_pixel(2, 0)[0], 0);
        assert!(paint_brush_segment(&mut click, [0.; 2], [f32::NAN; 2], 1., 1.).is_err());
        Ok(())
    }

    #[test]
    fn diagonal_brush_work_scales_with_the_visible_strip() -> Result<()> {
        let mut mask = GrayImage::new(1024, 1024);
        let mut work = 0;
        raster_segment(&mut mask, [0.; 2], [1024.; 2], 2., 1., &mut work)?;
        assert!(work <= 1024 * 10);
        assert!((0..1024).all(|i| mask.get_pixel(i, i)[0] == 255));
        Ok(())
    }

    #[test]
    fn small_brush_uses_only_local_memory_and_clips_at_the_image_boundary() -> Result<()> {
        let local = brush([16000, 5000], &[[359.5, 120.5]], 2., 1.)?.unwrap();
        assert_eq!(local.mask.dimensions(), (5, 5));
        assert_eq!(local.weight(359, 120), 255);
        assert_eq!(local.weight(0, 0), 0);
        assert!(brush([16000, 5000], &[[-250., 25.]], 8., 1.)?.is_none());
        let mut editor = Editor::new(sample())?;
        editor.erase_stroke(&[[-100., 3.], [120., 3.]], 1., 1.)?;
        for x in 1..12 {
            assert_eq!(editor.image().get_pixel(x, 3)[3], 0)
        }
        assert_eq!(editor.image().get_pixel(7, 6)[3], 192);
        Ok(())
    }
}
