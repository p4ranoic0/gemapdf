//! Reconoce paths cuya única información en la región ya se ve fuera de ella:
//! fondos de celda, bandas y líneas de tabla que la atraviesan de lado a lado.
use crate::{images::geometry::Affine, TextRegion};

pub(super) const UNBOUNDED: [f64; 4] = [
    f64::NEG_INFINITY,
    f64::NEG_INFINITY,
    f64::INFINITY,
    f64::INFINITY,
];

/// Path en construcción, ya en espacio de página.
#[derive(Default)]
pub(super) struct Outline {
    /// Vértices de cada subpath; una curva sólo aporta aquí su extremo.
    subpaths: Vec<Vec<[f64; 2]>>,
    /// Caja de los puntos de control de cada curva.
    curves: Vec<[f64; 4]>,
    malformed: bool,
}

impl Outline {
    pub(super) fn start(&mut self, point: [f64; 2]) {
        self.subpaths.push(vec![point]);
    }

    pub(super) fn line(&mut self, point: [f64; 2]) {
        match self.subpaths.last_mut() {
            Some(subpath) => subpath.push(point),
            None => self.malformed = true,
        }
    }

    /// `points` son los operandos de `c`, `v` o `y`; el último es el extremo.
    pub(super) fn curve(&mut self, points: &[[f64; 2]]) {
        if let (Some(&[x, y]), Some(&end)) = (
            self.subpaths.last().and_then(|subpath| subpath.last()),
            points.last(),
        ) {
            let b = hull(points);
            self.curves
                .push([b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)]);
            self.line(end);
        } else {
            self.malformed = true;
        }
    }

    pub(super) fn close(&mut self) {
        if let Some(subpath) = self.subpaths.last_mut() {
            subpath.push(subpath[0]);
        }
    }

    pub(super) fn rect(&mut self, [x, y, w, h]: [f64; 4], ctm: Affine) {
        let corners = [[x, y], [x + w, y], [x + w, y + h], [x, y + h], [x, y]];
        self.subpaths
            .push(corners.into_iter().map(|p| ctm.point(p)).collect());
    }

    /// Recorte vigente tras `W`. Un rectángulo se sigue con exactitud; otra forma
    /// sólo si su borde queda lejos de la región, porque ahí no recorta nada.
    pub(super) fn clip(
        &self,
        current: Option<[f64; 4]>,
        regions: &[&TextRegion],
    ) -> Option<[f64; 4]> {
        let current = current?;
        if let ([only], true) = (self.subpaths.as_slice(), self.curves.is_empty()) {
            if let Some(rect) = rectangle(only) {
                return Some(intersection(current, rect));
            }
        }
        let mut crossings = Vec::new();
        let clear = !self.subpaths.is_empty()
            && self.crosses(regions, UNBOUNDED, true, [0.; 2], EXTENT, &mut crossings)
            && crossings.is_empty();
        clear.then_some(current)
    }

    /// Una pieza por subpath, y por tramo si es un trazo; con su grosor real.
    fn solids(&self, fill: bool, half: Option<[f64; 2]>) -> Vec<(usize, [f64; 4])> {
        let grown = |points: &[[f64; 2]], [dx, dy]: [f64; 2]| {
            let b = hull(points);
            [b[0] - dx, b[1] - dy, b[2] + dx, b[3] + dy]
        };
        let mut solids = Vec::new();
        for (i, subpath) in self.subpaths.iter().enumerate() {
            if fill {
                solids.push((i, grown(subpath, [0.; 2])));
            }
            if let Some(half) = half {
                solids.extend(subpath.windows(2).map(|ends| (i, grown(ends, half))));
            }
        }
        // De una curva sólo se sabe la caja: no se atribuye a ningún subpath.
        let half = half.unwrap_or([0.; 2]);
        solids.extend(
            self.curves
                .iter()
                .map(|b| (usize::MAX, grown(&[[b[0], b[1]], [b[2], b[3]]], half))),
        );
        solids.retain(|(_, b)| b[2] - b[0] > THIN && b[3] - b[1] > THIN);
        solids
    }

    /// `true` si cada borde queda a más de `margin` de la región o es una recta
    /// horizontal o vertical que la cruza entera y, aun recortada, asoma al menos
    /// `EXTENT` por ambos lados. Un extremo, una esquina o una curva no pasan.
    fn crosses(
        &self,
        regions: &[&TextRegion],
        clip: [f64; 4],
        fill: bool,
        [dx, dy]: [f64; 2],
        margin: f64,
        crossings: &mut Vec<(usize, [f64; 4])>,
    ) -> bool {
        let clear = |b: [f64; 4], r: &TextRegion| {
            !r.touches([b[0] - dx, b[1] - dy, b[2] + dx, b[3] + dy], margin)
        };
        let mut through = |i: usize, b: [f64; 4], r: &TextRegion| {
            let (right, top) = (r.x + r.width, r.y + r.height);
            if b[1] == b[3] && b[0] <= r.x - EXTENT && b[2] >= right + EXTENT {
                crossings.push((i, [r.x - EXTENT, b[1] - dy, r.x, b[3] + dy]));
                crossings.push((i, [right, b[1] - dy, right + EXTENT, b[3] + dy]));
                true
            } else if b[0] == b[2] && b[1] <= r.y - EXTENT && b[3] >= top + EXTENT {
                crossings.push((i, [b[0] - dx, r.y - EXTENT, b[2] + dx, r.y]));
                crossings.push((i, [b[0] - dx, top, b[2] + dx, top + EXTENT]));
                true
            } else {
                false
            }
        };
        !self.malformed
            && self
                .curves
                .iter()
                .all(|&b| regions.iter().all(|r| clear(b, r)))
            && self.subpaths.iter().enumerate().all(|(i, subpath)| {
                let mut edge = |ends: &[[f64; 2]]| {
                    let b = hull(ends);
                    regions
                        .iter()
                        .all(|r| clear(b, r) || through(i, intersection(b, clip), r))
                };
                subpath.windows(2).all(&mut edge)
                    // Rellenar cierra el subpath; un punto suelto se trata como borde.
                    && (!(fill || subpath.len() == 1)
                        || edge(&[subpath[0], subpath[subpath.len() - 1]]))
            })
    }
}

/// Cuánto debe asomar una recta, en puntos: más que el grosor `THIN` de una línea
/// que la cruce, para que una sola no la esconda.
const EXTENT: f64 = 4.;
const THIN: f64 = 3.;
/// Dueño de los bordes del recorte: el propio relleno los muestra, no los tapa.
const CLIP: usize = usize::MAX - 1;
/// Piezas cerca de la región a partir de las que se renuncia a compararlas.
const MAX_PIECES: usize = 4096;

/// Cómo se pinta un path.
pub(super) struct Paint {
    pub(super) clip: Option<[f64; 4]>,
    pub(super) fill: bool,
    /// Alcance del trazo, con uniones y remates; cero si no hay trazo.
    pub(super) reach: [f64; 2],
    /// Medio grosor del trazo.
    pub(super) half: Option<[f64; 2]>,
    /// Color liso y línea continua.
    pub(super) plain: bool,
}

/// Lo pintado hasta ahora cerca de la región.
#[derive(Default)]
pub(super) struct Painted {
    /// Tramos a la vista que prueban que una recta cruza la región.
    crossings: Vec<[f64; 4]>,
    /// Piezas anchas que podrían esconder esos tramos.
    solids: Vec<[f64; 4]>,
}

fn meet(a: &[f64; 4], b: &[f64; 4]) -> bool {
    a[0] <= b[2] && a[2] >= b[0] && a[1] <= b[3] && a[3] >= b[1]
}

impl Painted {
    /// Una imagen tapa como un relleno: `false` si esconde un tramo que prueba que
    /// una recta cruza la región. Se recuerda por si la recta viene después.
    pub(super) fn image(&mut self, bounds: [f64; 4], regions: &[&TextRegion]) -> bool {
        if !regions.iter().any(|r| r.touches(bounds, EXTENT)) {
            return true;
        }
        self.solids.push(bounds);
        self.solids.len() <= MAX_PIECES && !self.crossings.iter().any(|c| meet(c, &bounds))
    }

    /// `true` si `path` no deja en la región nada que no se vea también fuera de
    /// ella: ni termina, dobla o se curva dentro, ni algo tapa lo que asoma, antes
    /// (con el mismo color no se distinguiría), después o en el mismo path.
    ///
    /// shortcut: sólo cuentan piezas de más de `THIN` de lado; muchas líneas finas
    /// pegadas podrían tapar igual, y habría que sumar su cobertura para verlo.
    pub(super) fn accept(
        &mut self,
        path: &Outline,
        regions: &[&TextRegion],
        paint: &Paint,
        touching: bool,
    ) -> bool {
        let mut crossings = Vec::new();
        if touching && !paint.passes(path, regions, &mut crossings) {
            return false;
        }
        let mut solids = path.solids(paint.fill, paint.half);
        solids.retain(|(_, s)| regions.iter().any(|r| r.touches(*s, EXTENT)));
        if self.crossings.len() + crossings.len() > MAX_PIECES
            || self.solids.len() + solids.len() > MAX_PIECES
        {
            return false;
        }
        let surrounds = |b: &[f64; 4]| {
            regions.iter().any(|r| {
                b[0] <= r.x - EXTENT
                    && b[1] <= r.y - EXTENT
                    && b[2] >= r.x + r.width + EXTENT
                    && b[3] >= r.y + r.height + EXTENT
            })
        };
        let hidden = crossings.iter().any(|(owner, c)| {
            self.solids.iter().any(|s| meet(c, s))
                || solids
                    .iter()
                    .any(|(i, s)| *owner != CLIP && i != owner && meet(c, s))
        }) || self
            .crossings
            .iter()
            .any(|c| solids.iter().any(|(_, s)| meet(c, s)));
        self.crossings.extend(crossings.into_iter().map(|(_, c)| c));
        // Un fondo que rodea la región entera no esconde lo que se pinta encima.
        self.solids
            .extend(solids.into_iter().map(|(_, s)| s).filter(|s| !surrounds(s)));
        !hidden
    }
}

impl Paint {
    fn passes(
        &self,
        path: &Outline,
        regions: &[&TextRegion],
        crossings: &mut Vec<(usize, [f64; 4])>,
    ) -> bool {
        let Some(clip) = self.clip.filter(|_| self.plain) else {
            return false;
        };
        let [x0, y0, x1, y1] = clip;
        let window = Outline {
            subpaths: vec![vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]]],
            ..Outline::default()
        };
        // Sin rectas que crucen basta 1 pt de holgura: la región es uniforme. Si las
        // hay, ningún otro borde puede cortar el tramo que debe quedar a la vista.
        [1., EXTENT].into_iter().all(|margin| {
            if margin > 1. && crossings.is_empty() {
                return true;
            }
            crossings.clear();
            let mut edges = Vec::new();
            let passes = window.crosses(regions, UNBOUNDED, true, [0.; 2], margin, &mut edges)
                && path.crosses(regions, clip, self.fill, self.reach, margin, crossings);
            crossings.extend(edges.into_iter().map(|(_, c)| (CLIP, c)));
            passes
        })
    }
}

fn hull(points: &[[f64; 2]]) -> [f64; 4] {
    points.iter().fold(
        [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ],
        |b, p| {
            [
                b[0].min(p[0]),
                b[1].min(p[1]),
                b[2].max(p[0]),
                b[3].max(p[1]),
            ]
        },
    )
}

fn intersection(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    [
        a[0].max(b[0]),
        a[1].max(b[1]),
        a[2].min(b[2]),
        a[3].min(b[3]),
    ]
}

/// Los cuatro vértices de un rectángulo alineado con la página, en orden.
fn rectangle(points: &[[f64; 2]]) -> Option<[f64; 4]> {
    let points = match points {
        [a, .., z] if points.len() == 5 && a == z => &points[..4],
        _ => points,
    };
    let [a, b, c, d] = points else { return None };
    let turned = a[0] == b[0] && b[1] == c[1] && c[0] == d[0] && d[1] == a[1];
    let straight = a[1] == b[1] && b[0] == c[0] && c[1] == d[1] && d[0] == a[0];
    (turned || straight).then(|| hull(points))
}
