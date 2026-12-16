use super::Rect;

// Convención fila de PDF, como crate::matrix; f64 evita perder precisión al
// conjugar una CTM sesgada y serializar de nuevo las coordenadas.
#[derive(Debug, Clone, Copy)]
pub(super) struct Affine(pub [f64; 6]);

impl Affine {
    pub const IDENTITY: Self = Self([1., 0., 0., 1., 0., 0.]);

    pub fn mul(self, other: Self) -> Self {
        let [a, b, c, d, e, f] = self.0;
        let [g, h, i, j, k, l] = other.0;
        Self([
            a * g + b * i,
            a * h + b * j,
            c * g + d * i,
            c * h + d * j,
            e * g + f * i + k,
            e * h + f * j + l,
        ])
    }

    pub fn bounds(self) -> Rect {
        let [a, b, c, d, e, f] = self.0;
        let xs = [e, a + e, c + e, a + c + e];
        let ys = [f, b + f, d + f, b + d + f];
        let x = xs.into_iter().fold(f64::INFINITY, f64::min);
        let y = ys.into_iter().fold(f64::INFINITY, f64::min);
        Rect {
            x,
            y,
            width: xs.into_iter().fold(f64::NEG_INFINITY, f64::max) - x,
            height: ys.into_iter().fold(f64::NEG_INFINITY, f64::max) - y,
        }
    }

    pub fn mapping(self, target: Rect) -> Option<Self> {
        self.mapping_rect(self.bounds(), target)
    }

    pub fn mapping_rect(self, old: Rect, target: Rect) -> Option<Self> {
        let [a, b, c, d, e, f] = self.0;
        let det = a * d - b * c;
        if !det.is_finite() || det == 0. {
            return None;
        }
        let inverse = Self([
            d / det,
            -b / det,
            -c / det,
            a / det,
            (c * f - d * e) / det,
            (b * e - a * f) / det,
        ]);
        let sx = target.width / old.width;
        let sy = target.height / old.height;
        let map = Self([sx, 0., 0., sy, target.x - old.x * sx, target.y - old.y * sy]);
        let wrapped = self.mul(map).mul(inverse);
        wrapped.0.iter().all(|v| v.is_finite()).then_some(wrapped)
    }

    pub fn point(self, [x, y]: [f64; 2]) -> [f64; 2] {
        let [a, b, c, d, e, f] = self.0;
        [a * x + c * y + e, b * x + d * y + f]
    }
}
