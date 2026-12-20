//! Clips explícitos y grupos con una única operación de pintura.
use super::{geometry::Affine, Failure, Rect};

#[derive(Clone, Copy)]
pub(super) enum ImageClip {
    Unclipped,
    // Clip compartido que no recorta la imagen. Sólo el Do se transforma;
    // el destino también debe quedar completamente dentro del clip.
    Contained(Rect),
    Shared,
    Group {
        visible: Option<Rect>,
        insert: usize,
        ctm: Affine,
    },
}

impl ImageClip {
    pub fn visible(self, ctm: Affine) -> Option<Rect> {
        match self {
            Self::Unclipped | Self::Contained(_) => Some(ctm.bounds()),
            Self::Group { visible, .. } => visible,
            Self::Shared => None,
        }
    }
}

#[derive(Clone, Copy)]
struct ActiveClip {
    bounds: Option<Rect>,
    rectangular: bool,
    // Grupo que estableció el primer clip aún activo; None significa raíz.
    owner: Option<usize>,
}

struct Group {
    parent: Option<usize>,
    saved_clip: Option<ActiveClip>,
    insert: usize,
    ctm: Affine,
    paints: usize,
    outermost: Option<usize>,
}

#[derive(Default)]
pub(super) struct Tracker {
    groups: Vec<Group>,
    scope: Option<usize>,
    active: Option<ActiveClip>,
    paints: usize,
    images: Vec<(Option<usize>, Option<ActiveClip>)>,
    path: Path,
    pending: bool,
}

impl Tracker {
    pub fn begin(&mut self, insert: usize, ctm: Affine) {
        self.groups.push(Group {
            parent: self.scope,
            saved_clip: self.active,
            insert,
            ctm,
            paints: self.paints,
            outermost: None,
        });
        self.scope = Some(self.groups.len() - 1);
    }

    pub fn end(&mut self) -> Result<(), Failure> {
        let group = &mut self.groups[self.scope.ok_or(Failure::Content)?];
        group.paints = self.paints - group.paints;
        self.active = group.saved_clip;
        self.scope = group.parent;
        Ok(())
    }

    pub fn paint(&mut self) {
        self.paints += 1;
    }

    pub fn image(&mut self) {
        self.images.push((self.scope, self.active));
        self.paint();
    }

    pub fn finish(&mut self) {
        // Padres antes que hijos: resuelve el ancestro limpio más externo
        // en tiempo lineal, sin recorrer la pila por cada invocación.
        for i in 0..self.groups.len() {
            if self.groups[i].paints == 1 {
                self.groups[i].outermost = Some(
                    self.groups[i]
                        .parent
                        .and_then(|p| self.groups[p].outermost)
                        .unwrap_or(i),
                );
            }
        }
    }

    pub fn resolve(&self, index: usize, image: Rect) -> ImageClip {
        let (scope, active) = self.images[index];
        let Some(active) = active else {
            return ImageClip::Unclipped;
        };
        let candidate = scope.and_then(|s| self.groups[s].outermost);
        // Ambos índices pertenecen a la misma cadena de ancestros. El grupo
        // debe contener también el clip heredado, no sólo la invocación.
        match candidate.zip(active.owner) {
            Some((id, owner)) if id <= owner => ImageClip::Group {
                visible: active.bounds.and_then(|b| b.intersection(image)),
                insert: self.groups[id].insert,
                ctm: self.groups[id].ctm,
            },
            _ => match active
                .bounds
                .filter(|bounds| active.rectangular && bounds.contains(image))
            {
                Some(bounds) => ImageClip::Contained(bounds),
                None => ImageClip::Shared,
            },
        }
    }

    pub fn path(&mut self, op: &[u8], values: &[f64]) -> Result<(), Failure> {
        self.path.add(op, values)
    }

    pub fn clip(&mut self) {
        self.pending = true;
    }

    pub fn end_path(&mut self, ctm: Affine) -> Result<(), Failure> {
        if self.pending {
            let bounds = self.path.bounds(ctm)?;
            // Una caja envolvente no basta para probar contención: acepta
            // sólo un único re con sus lados paralelos a los ejes de página.
            let [a, b, c, d, _, _] = ctm.0;
            let rectangular = self.path.rectangle && ((b == 0. && c == 0.) || (a == 0. && d == 0.));
            self.active = Some(match self.active {
                Some(active) => ActiveClip {
                    bounds: active
                        .bounds
                        .zip(bounds)
                        .and_then(|(a, b)| a.intersection(b)),
                    owner: active.owner,
                    rectangular: active.rectangular && rectangular,
                },
                None => ActiveClip {
                    bounds,
                    owner: self.scope,
                    rectangular,
                },
            });
        }
        self.path = Path::default();
        self.pending = false;
        Ok(())
    }
}

type Point = [f64; 2];

enum Segment {
    Point(Point),
    Curve([Point; 4]),
}

#[derive(Default)]
struct Path {
    segments: Vec<Segment>,
    rectangle: bool,
    current: Option<Point>,
    start: Option<Point>,
}

impl Path {
    fn add(&mut self, op: &[u8], v: &[f64]) -> Result<(), Failure> {
        let arity = match op {
            b"m" | b"l" => 2,
            b"c" => 6,
            b"v" | b"y" | b"re" => 4,
            b"h" => 0,
            _ => return Err(Failure::Content),
        };
        if v.len() != arity {
            return Err(Failure::Content);
        }
        self.rectangle = op == b"re" && self.segments.is_empty();
        match op {
            b"m" | b"l" => {
                if op == b"l" && self.current.is_none() {
                    return Err(Failure::Content);
                }
                let p = [v[0], v[1]];
                self.segments.push(Segment::Point(p));
                self.current = Some(p);
                if op == b"m" {
                    self.start = Some(p);
                }
            }
            b"re" => {
                for p in [
                    [v[0], v[1]],
                    [v[0] + v[2], v[1]],
                    [v[0] + v[2], v[1] + v[3]],
                    [v[0], v[1] + v[3]],
                ] {
                    self.segments.push(Segment::Point(p));
                }
                self.current = Some([v[0], v[1]]);
                self.start = self.current;
            }
            b"h" => self.current = Some(self.start.ok_or(Failure::Content)?),
            _ => {
                let p = self.current.ok_or(Failure::Content)?;
                let curve = match op {
                    b"c" => [p, [v[0], v[1]], [v[2], v[3]], [v[4], v[5]]],
                    b"v" => [p, p, [v[0], v[1]], [v[2], v[3]]],
                    _ => [p, [v[0], v[1]], [v[2], v[3]], [v[2], v[3]]],
                };
                self.current = Some(curve[3]);
                self.segments.push(Segment::Curve(curve));
            }
        }
        Ok(())
    }

    fn bounds(&self, ctm: Affine) -> Result<Option<Rect>, Failure> {
        let mut min = [f64::INFINITY; 2];
        let mut max = [f64::NEG_INFINITY; 2];
        let mut include = |p: Point| -> Result<(), Failure> {
            for axis in 0..2 {
                if !p[axis].is_finite() {
                    return Err(Failure::Content);
                }
                min[axis] = min[axis].min(p[axis]);
                max[axis] = max[axis].max(p[axis]);
            }
            Ok(())
        };
        for segment in &self.segments {
            match segment {
                Segment::Point(p) => include(ctm.point(*p))?,
                Segment::Curve(points) => {
                    let points = points.map(|p| ctm.point(p));
                    include(points[0])?;
                    include(points[3])?;
                    for axis in 0..2 {
                        let [p0, p1, p2, p3] = points.map(|p| p[axis]);
                        // Raíces de la derivada de Bézier (dividida por 3).
                        let a = -p0 + 3. * p1 - 3. * p2 + p3;
                        let b = 2. * (p0 - 2. * p1 + p2);
                        let c = p1 - p0;
                        let roots = if a == 0. {
                            [-c / b, f64::NAN]
                        } else {
                            let d = (b * b - 4. * a * c).sqrt();
                            [(-b + d) / (2. * a), (-b - d) / (2. * a)]
                        };
                        for t in roots.into_iter().filter(|t| *t > 0. && *t < 1.) {
                            let s = 1. - t;
                            include([0, 1].map(|i| {
                                s * s * s * points[0][i]
                                    + 3. * s * s * t * points[1][i]
                                    + 3. * s * t * t * points[2][i]
                                    + t * t * t * points[3][i]
                            }))?;
                        }
                    }
                }
            }
        }
        let rect = Rect {
            x: min[0],
            y: min[1],
            width: max[0] - min[0],
            height: max[1] - min[1],
        };
        Ok(rect.valid().then_some(rect))
    }
}
