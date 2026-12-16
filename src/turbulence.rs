//! feTurbulence SVG, modalità fractalNoise senza raccordo fra tessere.
//! Le coordinate sono espresse in pixel. La mappa serve per lo spostamento RG.
const MODULUS: i64 = 2_147_483_647;
const SIZE: usize = 256;
const MASK: usize = SIZE - 1;

struct ParkMiller(i64);

impl ParkMiller {
    fn new(seed: i32) -> Self {
        let n = i64::from(seed);
        Self(if n <= 0 {
            1 - n % (MODULUS - 1)
        } else {
            n.min(MODULUS - 1)
        })
    }

    fn next(&mut self) -> i64 {
        self.0 = self.0 * 16_807 % MODULUS;
        self.0
    }
}

struct Lattice {
    permutation: [usize; SIZE],
    gradients: [[[f64; 2]; 2]; SIZE],
}

impl Lattice {
    fn new(seed: i32) -> Self {
        let mut rng = ParkMiller::new(seed);
        let mut gradients = [[[0.; 2]; 2]; SIZE];
        // La specifica inizializza i quattro canali in sequenza prima di
        // permutare il reticolo. Anche B e A consumano due estrazioni per nodo.
        for channel in 0..4 {
            for node in &mut gradients {
                let x = (rng.next() % 512 - 256) as f64;
                let y = (rng.next() % 512 - 256) as f64;
                if let Some(g) = node.get_mut(channel) {
                    let length = (x * x + y * y).sqrt();
                    if length > 0. {
                        *g = [x / length, y / length];
                    }
                }
            }
        }
        let mut permutation = std::array::from_fn(|i| i);
        for i in (1..SIZE).rev() {
            permutation.swap(i, rng.next() as usize & MASK);
        }
        Self {
            permutation,
            gradients,
        }
    }

    fn noise(&self, x: f64, y: f64) -> [f64; 2] {
        let i = x.floor();
        let j = y.floor();
        let (u, v) = (x - i, y - j);
        let sx = u * u * (3. - 2. * u);
        let sy = v * v * (3. - 2. * v);
        let p = &self.permutation;
        let left = p[i as usize & MASK];
        let right = p[(i as usize + 1) & MASK];
        let row = |index: usize, dy: f64| {
            let a = self.gradients[p[(left + index) & MASK]];
            let b = self.gradients[p[(right + index) & MASK]];
            let interpolate = |k: usize| {
                let first = u * a[k][0] + dy * a[k][1];
                let second = (u - 1.) * b[k][0] + dy * b[k][1];
                first + sx * (second - first)
            };
            [interpolate(0), interpolate(1)]
        };
        let top = row(j as usize, v);
        let bottom = row(j as usize + 1, v - 1.);
        std::array::from_fn(|k| top[k] + sy * (bottom[k] - top[k]))
    }
}

/// Un pixel per nodo di campionamento, origine (0, 0), senza conversione gamma.
pub(super) fn fractal_map(side: usize, frequency: [f32; 2], octaves: u32, seed: i32) -> Vec<u8> {
    let Some(len) = side.checked_mul(side).and_then(|n| n.checked_mul(4)) else {
        return Vec::new();
    };
    let mut rgba = Vec::new();
    if len == 0 || rgba.try_reserve_exact(len).is_err() {
        return rgba;
    }
    let lattice = Lattice::new(seed);
    // Il reticolo si ripete ogni 256 celle. Ridurre la frequenza evita
    // indici fuori intervallo anche con frequenze molto alte.
    let [fx, fy] = frequency.map(|f| {
        if f.is_finite() {
            f64::from(f.max(0.)) % SIZE as f64
        } else {
            0.
        }
    });
    for y in 0..side {
        for x in 0..side {
            let (mut px, mut py) = (x as f64 * fx, y as f64 * fy);
            let mut weight = 1.;
            let mut sum = [0.; 2];
            for _ in 0..octaves {
                // In un vertice il rumore è nullo anche in tutte le ottave successive.
                if px.fract() == 0. && py.fract() == 0. {
                    break;
                }
                let [r, g] = lattice.noise(px, py);
                sum[0] += r * weight;
                sum[1] += g * weight;
                weight *= 0.5;
                px *= 2.;
                py *= 2.;
                if px >= SIZE as f64 {
                    px %= SIZE as f64;
                }
                if py >= SIZE as f64 {
                    py %= SIZE as f64;
                }
            }
            let [r, g] = sum.map(|value| ((1. + value) * 127.5).round().clamp(0., 255.) as u8);
            rgba.extend_from_slice(&[r, g, 128, 255]);
        }
    }
    rgba
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sequenza_e_normalizzazione_del_seme() {
        let mut rng = ParkMiller::new(1);
        for _ in 0..9999 {
            rng.next();
        }
        assert_eq!(rng.next(), 1_043_618_065);
        assert_eq!(ParkMiller::new(i32::MIN).0, 3);
        assert_eq!(ParkMiller::new(i32::MAX).0, MODULUS - 1);
        let map = |seed| fractal_map(16, [0.25, 0.0625], 4, seed);
        assert_eq!(map(0), map(1));
        assert_eq!(map(-9), map(10));
        assert_ne!(map(2), map(1));
    }

    #[test]
    fn campioni_rg_con_frequenze_asimmetriche() {
        let map = fractal_map(8, [0.125, 0.25], 3, 1);
        assert_eq!(map.len(), 8 * 8 * 4);
        for (x, y, r, g) in [
            (0, 0, 128, 128),
            (1, 1, 157, 107),
            (3, 5, 117, 147),
            (6, 7, 159, 86),
            (7, 4, 127, 116),
        ] {
            let at = (8 * y + x) * 4;
            assert_eq!(map[at..at + 4], [r, g, 128, 255]);
        }
        assert!(map.as_chunks::<4>().0.iter().all(|p| p[2..] == [128, 255]));
    }

    #[test]
    fn neutro_e_limiti() {
        assert!(fractal_map(0, [0.1; 2], 2, 5).is_empty());
        assert!(fractal_map(usize::MAX, [0.1; 2], 2, 5).is_empty());
        let neutral = [128, 128, 128, 255].repeat(16);
        assert_eq!(fractal_map(4, [0.21; 2], 0, 7), neutral);
        assert_eq!(fractal_map(4, [0., 0.], u32::MAX, 7), neutral);
        assert_eq!(
            fractal_map(4, [256.5, 256.25], u32::MAX, 9),
            fractal_map(4, [0.5, 0.25], 2, 9)
        );
    }
}
