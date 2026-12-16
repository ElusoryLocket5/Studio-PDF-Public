//! Correzioni fotografiche locali. Il campione rimane immutabile per tutto
//! il tratto e ogni operazione riuscita occupa un solo passo nella cronologia.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ScanMode {
    Color,
    Gray,
    Binary,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Scan {
    pub mode: ScanMode,
    pub strength: u8,
    pub threshold: u8,
}

impl Default for Scan {
    fn default() -> Self {
        Self {
            mode: ScanMode::Color,
            strength: 90,
            threshold: 165,
        }
    }
}

fn luminance(rgb: &[u8; 4]) -> u8 {
    ((54 * u32::from(rgb[0]) + 183 * u32::from(rgb[1]) + 19 * u32::from(rgb[2]) + 128) >> 8) as u8
}

// Stima del bianco locale sul percentile alto, per non interpretare
// i tratti di penna come ombre. I campioni trasparenti sono esclusi.
struct Paper {
    white: Vec<f32>,
    width: u32,
    height: u32,
    step: u32,
}
impl Paper {
    fn new(src: &RgbaImage) -> Self {
        let (w, h) = src.dimensions();
        let step = (w.min(h) / 20).max(12);
        let width = w.div_ceil(step);
        let height = h.div_ceil(step);
        let mut white = Vec::with_capacity((width * height) as usize);
        for ty in 0..height {
            for tx in 0..width {
                let mut hist = [0u32; 256];
                let mut count = 0;
                for y in ty * step..((ty + 1) * step).min(h) {
                    for x in tx * step..((tx + 1) * step).min(w) {
                        let p = &src.get_pixel(x, y).0;
                        if p[3] >= 128 {
                            hist[luminance(p) as usize] += 1;
                            count += 1;
                        }
                    }
                }
                let mut sum = 0;
                let mut paper = 255;
                for (i, &n) in hist.iter().enumerate().rev() {
                    sum += n;
                    if sum * 8 >= count {
                        paper = i;
                        break;
                    }
                }
                // Evita la sovraesposizione di foto o grandi aree di inchiostro.
                white.push(paper.max(96) as f32);
            }
        }
        Self {
            white,
            width,
            height,
            step,
        }
    }

    fn level(&self, x: u32, y: u32) -> f32 {
        let position = |p: u32, max: u32| {
            let f = ((p as f32 + 0.5) / self.step as f32 - 0.5).clamp(0., (max - 1) as f32);
            let low = f.floor() as u32;
            (low, (low + 1).min(max - 1), f.fract())
        };
        let (left, right, dx) = position(x, self.width);
        let (top, bottom, dy) = position(y, self.height);
        let row = |y| {
            let at = |x| self.white[(y * self.width + x) as usize];
            at(left) * (1. - dx) + at(right) * dx
        };
        row(top) * (1. - dy) + row(bottom) * dy
    }
}

impl Scan {
    pub fn apply(self, src: &RgbaImage) -> Result<RgbaImage> {
        validate_image(src)?;
        if self.strength > 100 {
            return Err("Intensità non valida.".into());
        }
        let paper = Paper::new(src);
        let weight = self.strength as f32 / 100.;
        Ok(RgbaImage::from_fn(src.width(), src.height(), |x, y| {
            let mut p = *src.get_pixel(x, y);
            if p[3] == 0 {
                return p;
            }
            let gain = 1. + weight * (255. / paper.level(x, y) - 1.);
            let scale = |v: u8| (v as f32 * gain).round().min(255.) as u8;
            match self.mode {
                ScanMode::Color => {
                    for v in &mut p.0[..3] {
                        *v = scale(*v);
                    }
                }
                ScanMode::Gray | ScanMode::Binary => {
                    let mut l = scale(luminance(&p.0));
                    if self.mode == ScanMode::Binary {
                        l = if l < self.threshold { 0 } else { 255 };
                    }
                    p.0[..3].fill(l);
                }
            }
            p
        }))
    }
}

/// Riempimento per intervalli orizzontali, con un bit per pixel e pila limitata.
/// La selezione manuale parte da un click, quella automatica da tutti i bordi.
fn flood(
    [w, h]: [u32; 2],
    seeds: impl IntoIterator<Item = [u32; 2]>,
    matches: impl Fn(u32, u32) -> bool,
    mut erase: impl FnMut(u32, u32),
) -> Result<()> {
    let mut seen = vec![0u8; ((w * h) as usize).div_ceil(8)];
    let open = |seen: &[u8], x: u32, y: u32| {
        let i = (y * w + x) as usize;
        seen[i / 8] & (1 << (i % 8)) == 0 && matches(x, y)
    };
    let mut todo: Vec<_> = seeds.into_iter().collect();
    while let Some([x, y]) = todo.pop() {
        if !open(&seen, x, y) {
            continue;
        }
        let mut left = x;
        while left > 0 && open(&seen, left - 1, y) {
            left -= 1;
        }
        let mut right = x;
        while right + 1 < w && open(&seen, right + 1, y) {
            right += 1;
        }
        for xx in left..=right {
            let i = (y * w + xx) as usize;
            seen[i / 8] |= 1 << (i % 8);
            erase(xx, y);
        }
        for yy in [y.wrapping_sub(1), y + 1] {
            if yy >= h {
                continue;
            }
            let mut in_run = false;
            for xx in left..=right {
                let available = open(&seen, xx, yy);
                if available && !in_run {
                    if todo.len() >= 1_000_000 {
                        return Err("Sfondo troppo frammentato. Riduci la tolleranza.".into());
                    }
                    todo.push([xx, yy]);
                }
                in_run = available;
            }
        }
    }
    Ok(())
}

fn perimeter(w: u32, h: u32) -> impl Iterator<Item = [u32; 2]> {
    (0..w)
        .flat_map(move |x| [[x, 0], [x, h - 1]])
        .chain((1..h - 1).flat_map(move |y| [[0, y], [w - 1, y]]))
}

fn distance(pixel: &[u8; 4], key: &[u8; 3]) -> u8 {
    (0..3).map(|i| key[i].abs_diff(pixel[i])).max().unwrap_or(0)
}

const UNCERTAIN: &str = "Sfondo non uniforme o soggetto poco distinto. Prova «Sfondo per colore».";

/// Mediana del perimetro e rumore al 90° percentile. Tolleriamo piccoli artefatti
/// JPEG e un oggetto che tocca un bordo, senza campionare pixel invisibili.
fn uniform_key(src: &RgbaImage) -> Result<([u8; 3], u8)> {
    let (w, h) = src.dimensions();
    if w < 5 || h < 5 {
        return Err(UNCERTAIN.into());
    }
    let mut samples: Vec<_> = perimeter(w, h)
        .map(|[x, y]| src.get_pixel(x, y).0)
        .filter(|p| p[3] >= 224)
        .collect();
    if samples.len() * 4 < 3 * (2 * (w + h) - 4) as usize {
        return Err(UNCERTAIN.into());
    }
    let mid = samples.len() / 2;
    let key = std::array::from_fn(|k| samples.select_nth_unstable_by_key(mid, |p| p[k]).1[k]);
    let upper = samples.len() * 9 / 10;
    let noise = distance(
        samples
            .select_nth_unstable_by_key(upper, |p| distance(p, &key))
            .1,
        &key,
    );
    if noise > 16 {
        return Err(UNCERTAIN.into());
    }
    Ok((key, (noise * 2 + 3).min(28)))
}

fn interior(mask: &[u8], i: usize, stride: usize) -> bool {
    (i.is_multiple_of(stride) || mask[i - 1] >= 240)
        && (i % stride == stride - 1 || mask[i + 1] >= 240)
        && (i < stride || mask[i - stride] >= 240)
        && (i + stride >= mask.len() || mask[i + stride] >= 240)
}

/// Cerca campioni affidabili su entrambi i lati del contorno. In assenza
/// di contrasto o con colori incompatibili conserva la maschera di partenza.
fn refine_edge(src: &RgbaImage, mask: &[u8], x: u32, y: u32, pixel: &mut [u8; 4]) {
    let (w, h) = src.dimensions();
    let mut fg = None;
    let mut bg = None;
    let mut best = [u32::MAX; 2];
    for yy in y.saturating_sub(2)..=(y + 2).min(h - 1) {
        for xx in x.saturating_sub(2)..=(x + 2).min(w - 1) {
            let d = x.abs_diff(xx).pow(2) + y.abs_diff(yy).pow(2);
            if d == 0 {
                continue;
            }
            let i = (yy * w + xx) as usize;
            let sample = src.get_pixel(xx, yy);
            if sample[3] != 255 {
                continue;
            }
            if mask[i] <= 12 && d < best[0] {
                bg = Some(sample);
                best[0] = d;
            } else if mask[i] >= 240 && d < best[1] && interior(mask, i, w as usize) {
                fg = Some(sample);
                best[1] = d;
            }
        }
    }
    let (Some(fg), Some(bg)) = (fg, bg) else {
        return;
    };
    // Stima la copertura dalla proiezione RGB, C = a F + (1-a) B.
    let mut norm = 0i32;
    let mut dot = 0i32;
    for k in 0..3 {
        let v = i32::from(fg[k]) - i32::from(bg[k]);
        norm += v * v;
        dot += v * (i32::from(pixel[k]) - i32::from(bg[k]));
    }
    if norm < 24 * 24 {
        return;
    }
    let coverage = ((255 * dot + norm / 2) / norm).clamp(0, 255) as u8;
    if !(12..=247).contains(&coverage)
        || (pixel[3] != 255 && coverage.abs_diff(pixel[3]) > 96)
        || (0..3).any(|k| mix(bg[k], fg[k], coverage).abs_diff(pixel[k]) > 8)
    {
        return;
    }
    pixel[3] = coverage;
    pixel[..3].copy_from_slice(&fg.0[..3]);
}

impl Editor {
    fn commit_cleanup(&mut self, out: RgbaImage) {
        self.commit(
            out,
            self.state.reference.clone(),
            self.state.geometry.clone(),
        );
    }

    pub fn clean_scan(&mut self, settings: Scan) -> Result<()> {
        self.commit_cleanup(settings.apply(self.image())?);
        Ok(())
    }

    /// Timbro correttivo. Ricava una correzione robusta del colore confrontando
    /// il perimetro del tratto con lo stesso perimetro nella zona da copiare.
    /// La mediana esclude gli scarti estremi e il dettaglio resta quello della sorgente.
    pub fn blend_stroke(
        &mut self,
        source: [f32; 2],
        points: &[[f32; 2]],
        radius: f32,
        opacity: f32,
    ) -> Result<()> {
        let [w, h] = self.pixels();
        if !(0.0..w as f32).contains(&source[0]) || !(0.0..h as f32).contains(&source[1]) {
            return Err("Scegli una nuova origine sulla foto.".into());
        }
        let Some(coverage) = brush([w, h], points, radius, opacity)? else {
            return Ok(());
        };
        let dx = (source[0] - points[0][0]).round() as i32;
        let dy = (source[1] - points[0][1]).round() as i32;
        let src = self.image();
        let sample =
            |x: u32, y: u32| src.get_pixel_checked((x as i32 + dx) as u32, (y as i32 + dy) as u32);
        let mut histogram = [[0u32; 511]; 3];
        let mut count = 0;
        for (x, y, _) in coverage.active() {
            for (xx, yy) in [
                (x.wrapping_sub(1), y),
                (x + 1, y),
                (x, y.wrapping_sub(1)),
                (x, y + 1),
            ] {
                if coverage.weight(xx, yy) > 0 || xx >= w || yy >= h {
                    continue;
                }
                let dst = src.get_pixel(xx, yy);
                let Some(other) = sample(xx, yy) else {
                    continue;
                };
                if dst[3] < 128 || other[3] < 128 {
                    continue;
                }
                for k in 0..3 {
                    histogram[k][255 + dst[k] as usize - other[k] as usize] += 1;
                }
                count += 1;
            }
        }
        if count == 0 {
            return Err("Scegli una zona visibile e lascia un bordo attorno al ritocco.".into());
        }
        let delta = histogram.map(|hist| {
            let mut sum = 0;
            hist.iter()
                .position(|&n| {
                    sum += n;
                    sum > count / 2
                })
                .unwrap_or(255) as i32
                - 255
        });
        let mut out = src.clone();
        let mut sampled = false;
        for (x, y, weight) in coverage.active() {
            let Some(other) = sample(x, y) else {
                continue;
            };
            let dst = out.get_pixel_mut(x, y);
            if dst[3] == 0 || other[3] == 0 {
                continue;
            }
            sampled = true;
            let alpha = ((u32::from(weight) * u32::from(other[3]) + 127) / 255) as u8;
            for k in 0..3 {
                let adjusted = (i32::from(other[k]) + delta[k]).clamp(0, 255) as u8;
                dst[k] = mix(dst[k], adjusted, alpha);
            }
        }
        if !sampled {
            return Err("L’origine del timbro è fuori dalla zona visibile.".into());
        }
        self.commit_cleanup(out);
        Ok(())
    }

    /// Selezione per colore. La variante contigua si espande per intervalli
    /// orizzontali. Usa un bit per pixel e una pila con limite esplicito.
    pub fn erase_color(
        &mut self,
        point: [u32; 2],
        tolerance: u8,
        connected: bool,
        soft: bool,
    ) -> Result<()> {
        let src = self.image();
        let [w, h] = self.pixels();
        let Some(key) = src
            .get_pixel_checked(point[0], point[1])
            .filter(|p| p[3] != 0)
        else {
            return Err("Scegli un colore visibile dello sfondo.".into());
        };
        let weight = |x: u32, y: u32| {
            let p = src.get_pixel(x, y);
            if p[3] == 0 {
                return 0;
            }
            let distance = (0..3).map(|i| key[i].abs_diff(p[i])).max().unwrap_or(0);
            if distance > tolerance {
                return 0;
            }
            let feather = tolerance / 3;
            if !soft || feather == 0 || distance <= tolerance - feather {
                255
            } else {
                ((tolerance - distance + 1) as u32 * 255 / (feather + 1) as u32) as u8
            }
        };
        let mut out = src.clone();
        let mut erase = |x: u32, y: u32| {
            let alpha = &mut out.get_pixel_mut(x, y)[3];
            *alpha = mix(*alpha, 0, weight(x, y));
        };
        if !connected {
            for y in 0..h {
                for x in 0..w {
                    erase(x, y);
                }
            }
        } else {
            flood([w, h], [point], |x, y| weight(x, y) != 0, erase)?;
        }
        self.commit_cleanup(out);
        Ok(())
    }

    /// Rimuove solo le zone comunicanti con il perimetro. Una zona dello
    /// stesso colore dentro il soggetto non viene cancellata.
    pub fn remove_uniform_background(&mut self) -> Result<()> {
        let src = self.image();
        let [w, h] = self.pixels();
        let (key, tolerance) = uniform_key(src)?;
        let mut mask = vec![255; (w * h) as usize];
        flood(
            [w, h],
            perimeter(w, h),
            |x, y| {
                let p = src.get_pixel(x, y);
                p[3] == 0 || distance(&p.0, &key) <= tolerance
            },
            |x, y| mask[(y * w + x) as usize] = 0,
        )?;
        self.commit_foreground(&mask, true)
    }

    /// Mantiene le regioni certe di Vision, affina solo i bordi semitrasparenti.
    pub fn apply_foreground_mask(&mut self, mask: &[u8]) -> Result<()> {
        self.commit_foreground(mask, false)
    }

    /// Affina a risoluzione piena, senza aumentare l'alpha nativo. Solo la maschera
    /// binaria dello sfondo uniforme deve ricostruire la sfumatura da zero.
    fn commit_foreground(&mut self, mask: &[u8], binary: bool) -> Result<()> {
        let src = self.image();
        let (w, h) = src.dimensions();
        if mask.len() != (w * h) as usize {
            return Err("La maschera non corrisponde alle dimensioni della foto.".into());
        }
        // Se rimangono solo pochi pixel (ad es. rumore di compressione), evita
        // di presentare come riuscita una foto quasi completamente cancellata.
        let (mut visible, mut kept, mut removed) = (0usize, 0usize, 0usize);
        for (p, &alpha) in src.pixels().zip(mask) {
            if p[3] == 0 {
                continue;
            }
            visible += 1;
            kept += usize::from(alpha >= 192);
            removed += usize::from(alpha <= 63);
        }
        if kept < (visible / 1000).max(4) || removed < 4 {
            return Err("Separazione incerta. Foto invariata. Prova «Sfondo per colore».".into());
        }
        let mut out = src.clone();
        for (i, (x, y, p)) in out.enumerate_pixels_mut().enumerate() {
            if p[3] == 0 {
                continue;
            }
            let original = p[3];
            p[3] = mix(0, original, mask[i]);
            if original == 255
                && p[3] > 0
                && (p[3] != 255 || (binary && !interior(mask, i, w as usize)))
            {
                refine_edge(src, mask, x, y, &mut p.0);
            }
        }
        self.commit_cleanup(out);
        Ok(())
    }

    /// Riduce le frange del vecchio sfondo campionando i colori interni vicini.
    /// L'opacità della maschera non cambia e l'originale resta recuperabile.
    pub fn clean_halos(&mut self) -> Result<()> {
        let src = self.image();
        let (w, h) = src.dimensions();
        let mut touched = false;
        let mut out = src.clone();
        for (x, y, p) in out.enumerate_pixels_mut() {
            if p[3] == 0 || p[3] == 255 {
                continue;
            }
            let mut sum = [0u32; 3];
            let mut total = 0;
            for yy in y.saturating_sub(2)..=(y + 2).min(h - 1) {
                for xx in x.saturating_sub(2)..=(x + 2).min(w - 1) {
                    let q = src.get_pixel(xx, yy);
                    if q[3] <= p[3] || q[3] < 224 {
                        continue;
                    }
                    let weight =
                        u32::from(q[3] - p[3]) * 16 / (1 + x.abs_diff(xx) + y.abs_diff(yy));
                    total += weight;
                    for k in 0..3 {
                        sum[k] += weight * u32::from(q[k]);
                    }
                }
            }
            if let Some(weight) = std::num::NonZeroU32::new(total) {
                touched = true;
                for k in 0..3 {
                    p[k] = mix(p[k], ((sum[k] + total / 2) / weight) as u8, 255 - p[3]);
                }
            }
        }
        if !touched {
            return Err(
                "Nessun bordo semitrasparente da ripulire. Rimuovi prima lo sfondo.".into(),
            );
        }
        self.commit_cleanup(out);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn uniform_cutout_keeps_enclosed_color_and_decodes_blended_fringe() -> Result<()> {
        // White outside, half-covered edge, interior white detail and native alpha.
        let original = RgbaImage::from_fn(25, 21, |x, y| match (x, y) {
            (11, 10) => Rgba([255; 4]),
            (12, 10) => Rgba([123, 12, 22, 94]),
            (13, 10) => Rgba([80, 90, 10, 0]),
            (4..=20, 4..=16) => Rgba([25, 65, 125, 255]),
            (3..=21, 3..=17) => Rgba([140, 160, 190, 255]),
            _ => Rgba([255; 4]),
        });
        let mut editor = Editor::new(original.clone())?;
        editor.remove_uniform_background()?;
        let cut = editor.image().clone();
        assert_eq!(cut.get_pixel(0, 0)[3], 0);
        let edge = cut.get_pixel(3, 10);
        assert_eq!(&edge.0[..3], &[25, 65, 125]);
        assert!(edge[3].abs_diff(128) <= 1);
        for x in 4..=20 {
            assert_eq!(cut.get_pixel(x, 10), original.get_pixel(x, 10));
        }
        let reopened = Editor::from_snapshot(editor.snapshot())?;
        assert_eq!(reopened.image(), &cut);
        assert!(editor.undo() && !editor.can_undo());
        assert_eq!(editor.image(), &original);
        assert!(editor.redo());
        assert_eq!(editor.image(), &cut);
        editor.restore_stroke(&[[0.5, 0.5]], 2., 1.)?;
        assert_eq!(editor.image().get_pixel(0, 0), original.get_pixel(0, 0));
        Ok(())
    }

    #[test]
    fn uniform_cutout_handles_noise_and_multiple_sides() -> Result<()> {
        let photo = RgbaImage::from_fn(48, 24, |x, y| {
            if (23..=24).contains(&x) {
                Rgba([180, 12, 54, 255])
            } else {
                Rgba([40 + ((x * 3 + y) % 7) as u8, 105, 66, 255])
            }
        });
        let mut editor = Editor::new(photo)?;
        editor.remove_uniform_background()?;
        for (x, _, p) in editor.image().enumerate_pixels() {
            assert_eq!(p[3], if (23..=24).contains(&x) { 255 } else { 0 });
        }
        Ok(())
    }

    #[test]
    fn soft_matte_removes_color_spill_and_preserves_uncertain_pixels() -> Result<()> {
        let source = RgbaImage::from_fn(20, 12, |x, y| match (x, y) {
            (0..=4, _) => Rgba([0, 200, 40, 255]),
            (5, 8) => Rgba([120, 120, 120, 80]),
            (5, 9) => Rgba([40, 40, 255, 255]),
            (5, _) => Rgba([100, 110, 30, 255]),
            _ => Rgba([200, 20, 20, 255]),
        });
        let mut editor = Editor::new(source.clone())?;
        let mask: Vec<_> = source
            .enumerate_pixels()
            .map(|(x, _, _)| match x {
                0..=4 => 0,
                5 => 164,
                _ => 255,
            })
            .collect();
        editor.apply_foreground_mask(&mask)?;
        let cut = editor.image();
        let edge = cut.get_pixel(5, 5);
        assert_eq!(&edge.0[..3], &[200, 20, 20]);
        assert!(edge[3].abs_diff(128) <= 1);
        assert_eq!(cut.get_pixel(5, 8).0, [120, 120, 120, mix(0, 80, 164)]);
        assert_eq!(cut.get_pixel(5, 9).0, [40, 40, 255, 164]);
        assert_eq!(cut.get_pixel(6, 5), source.get_pixel(6, 5));
        assert!(editor.undo() && !editor.can_undo());
        assert_eq!(editor.image(), &source);
        Ok(())
    }

    #[test]
    fn ambiguous_cutouts_never_touch_the_image_or_history() -> Result<()> {
        for original in [
            RgbaImage::from_fn(160, 160, |x, y| {
                if x == 20 && y < 8 {
                    Rgba([4, 80, 40, 255])
                } else {
                    Rgba([255; 4])
                }
            }),
            RgbaImage::from_pixel(15, 15, Rgba([255; 4])),
            RgbaImage::from_pixel(15, 15, Rgba([0; 4])),
            RgbaImage::from_fn(15, 15, |x, y| {
                Rgba([(x * 17) as u8, (y * 11) as u8, 24, 255])
            }),
        ] {
            let mut editor = Editor::new(original.clone())?;
            assert!(editor.remove_uniform_background().is_err());
            for mask in [vec![0; 4], vec![0; 225], vec![255; 225], vec![128; 225]] {
                assert!(editor.apply_foreground_mask(&mask).is_err());
            }
            assert_eq!(editor.image(), &original);
            assert!(!editor.can_undo() && !editor.changed());
        }
        Ok(())
    }

    #[test]
    fn corrected_stamp_preserves_detail_alpha_and_single_undo() -> Result<()> {
        let original = RgbaImage::from_fn(80, 40, |x, y| match (x, y) {
            (15, 20) => Rgba([90, 120, 165, 255]),
            (60, 20) => Rgba([250, 0, 0, 220]),
            (0..=34, _) => Rgba([70, 100, 140, 255]),
            _ => Rgba([140, 165, 180, 255]),
        });
        let mut editor = Editor::new(original.clone())?;
        editor.blend_stroke([15.5, 20.5], &[[60.5, 20.5]], 6., 1.)?;
        assert_eq!(editor.image().get_pixel(60, 20).0, [160, 185, 205, 220]);
        assert_eq!(editor.image().get_pixel(61, 20).0, [140, 165, 180, 255]);
        assert_eq!(editor.image().get_pixel(1, 1), original.get_pixel(1, 1));
        assert!(editor.undo() && !editor.can_undo());
        assert_eq!(editor.image(), &original);
        assert!(editor
            .blend_stroke([-1., 0.], &[[10., 10.]], 1., 1.)
            .is_err());
        assert!(editor
            .blend_stroke([1., 0.], &[[10., 10.]], f32::NAN, 1.)
            .is_err());
        assert!(!editor.changed());
        Ok(())
    }

    #[test]
    fn background_by_color_obeys_continuity_feather_and_restoration() -> Result<()> {
        let original = RgbaImage::from_fn(20, 12, |x, y| {
            if x == 7 {
                Rgba([10, 20, 30, 255])
            } else if x == 3 && y == 5 {
                Rgba([225, 225, 225, 240])
            } else if x == 1 && y == 0 {
                Rgba([255, 255, 255, 0])
            } else {
                Rgba([255, 255, 255, 255])
            }
        });
        let mut editor = Editor::new(original.clone())?;
        editor.erase_color([0, 0], 32, true, true)?;
        assert_eq!(editor.image().get_pixel(6, 11).0, [255, 255, 255, 0]);
        assert_eq!(editor.image().get_pixel(7, 11).0, [10, 20, 30, 255]);
        assert_eq!(editor.image().get_pixel(8, 11).0, [255; 4]);
        assert!((1..240).contains(&editor.image().get_pixel(3, 5)[3]));
        assert!(editor.erase_color([1, 0], 32, false, false).is_err());
        assert!(editor.undo() && !editor.can_undo());
        editor.erase_color([0, 0], 32, false, false)?;
        assert_eq!(editor.image().get_pixel(19, 11)[3], 0);
        editor.restore_stroke(&[[3.5, 5.5]], 4., 1.)?;
        assert_eq!(editor.image().get_pixel(3, 5), original.get_pixel(3, 5));
        assert_eq!(editor.image().get_pixel(1, 0)[3], 0);
        let reopened = Editor::from_snapshot(editor.snapshot())?;
        assert_eq!(reopened.image(), editor.image());
        Ok(())
    }

    #[test]
    fn feather_cleaning_keeps_every_alpha_and_only_changes_edges() -> Result<()> {
        let source = RgbaImage::from_fn(12, 10, |x, _| match x {
            0..=3 => Rgba([255, 255, 255, 0]),
            4 => Rgba([241, 230, 225, 72]),
            _ => Rgba([80, 70, 65, 255]),
        });
        let mut editor = Editor::new(source.clone())?;
        editor.clean_halos()?;
        for (x, y, p) in editor.image().enumerate_pixels() {
            let before = source.get_pixel(x, y);
            assert_eq!(p[3], before[3]);
            if x == 4 {
                assert!(p[0] < before[0])
            } else {
                assert_eq!(p, before);
            }
        }
        assert!(editor.undo());
        assert_eq!(editor.image(), &source);
        Ok(())
    }

    #[test]
    fn scan_removes_paper_shadow_without_losing_ink_or_geometry() -> Result<()> {
        let source = RgbaImage::from_fn(600, 150, |x, y| {
            let level = (140 + x / 6) as u8;
            match (x, y) {
                (_, 52..=53) => Rgba([18, 18, 18, 255]),
                (215..=220, _) => Rgba([24, 48, 170, 255]),
                (0, 0) => Rgba([12, 90, 120, 0]),
                _ => Rgba([level, level, level, 255]),
            }
        });
        let mut editor = Editor::new(source.clone())?;
        let values = Scan {
            strength: 100,
            ..Default::default()
        };
        editor.clean_scan(values)?;
        assert!(!editor.geometry_changed());
        assert_eq!(editor.pixels(), [600, 150]);
        assert!(editor.image().get_pixel(50, 70)[0] > 245);
        assert!(editor.image().get_pixel(530, 70)[0] > 245);
        assert!(editor.image().get_pixel(50, 52)[0] < 40);
        let signature = editor.image().get_pixel(217, 70);
        assert!(signature[2] > signature[0]);
        assert_eq!(editor.image().get_pixel(0, 0), source.get_pixel(0, 0));
        let gray = Scan {
            mode: ScanMode::Gray,
            ..values
        }
        .apply(&source)?;
        let ink = gray.get_pixel(217, 70);
        assert_eq!(ink[0], ink[2]);
        let bw = Scan {
            mode: ScanMode::Binary,
            ..values
        }
        .apply(&source)?;
        assert_eq!(bw.get_pixel(90, 52).0, [0, 0, 0, 255]);
        assert_eq!(bw.get_pixel(100, 77).0, [255; 4]);
        assert!(editor.undo() && !editor.changed());
        assert!(Scan {
            strength: 101,
            ..values
        }
        .apply(&source)
        .is_err());
        Ok(())
    }
}
