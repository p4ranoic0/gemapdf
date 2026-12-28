//! Recursos gráficos que no cambian las métricas del texto ni añaden pintura.
use lopdf::{Dictionary, Object};

use super::Graphics;
use crate::inspect::Inspector;

#[derive(Clone, Copy)]
pub(super) enum ColorSpace {
    Simple(usize),
    Indexed,
    Complex(usize),
    Pattern(usize),
}

impl ColorSpace {
    fn components(self) -> usize {
        match self {
            Self::Simple(n) | Self::Complex(n) | Self::Pattern(n) => n,
            Self::Indexed => 1,
        }
    }

    pub(super) fn text_safe(self) -> bool {
        matches!(self, Self::Simple(_) | Self::Indexed)
    }
}

pub(super) fn number(value: &Object) -> Option<f64> {
    let value = match value {
        Object::Integer(n) if (-9_007_199_254_740_992..=9_007_199_254_740_992).contains(n) => {
            *n as f64
        }
        Object::Real(n) => f64::from(*n),
        _ => return None,
    };
    value.is_finite().then_some(value)
}

fn dash<'a>(inspector: &mut Inspector<'a>, page: u32, values: &'a [Object]) -> Option<()> {
    if values.len() != 2 {
        return None;
    }
    let pattern = inspector.deref(&values[0], Some(page))?.as_array().ok()?;
    let mut positive = pattern.is_empty();
    for item in pattern {
        let value = number(inspector.deref(item, Some(page))?)?;
        if value < 0. {
            return None;
        }
        positive |= value > 0.;
    }
    let phase = number(inspector.deref(&values[1], Some(page))?)?;
    (positive && phase >= 0.).then_some(())
}

pub(super) fn intent(value: &Object) -> Option<()> {
    matches!(
        value.as_name().ok()?,
        b"AbsoluteColorimetric" | b"RelativeColorimetric" | b"Perceptual" | b"Saturation"
    )
    .then_some(())
}

pub(super) fn extgstate<'a>(
    inspector: &mut Inspector<'a>,
    resources: &[&'a Dictionary],
    page: u32,
    name: &[u8],
    state: &mut Graphics,
) -> Option<()> {
    let dict = inspector
        .resource(resources, b"ExtGState", name, page)?
        .as_dict()
        .ok()?;
    for (key, value) in dict {
        let value = inspector.deref(value, Some(page))?;
        match key.as_slice() {
            b"Type" => {
                if value.as_name().ok()? != b"ExtGState" {
                    return None;
                }
            }
            b"BM" => {
                if !matches!(value.as_name().ok()?, b"Normal" | b"Compatible") {
                    return None;
                }
            }
            b"ca" | b"CA" | b"SM" => {
                if !(0. ..=1.).contains(&number(value)?) {
                    return None;
                }
            }
            b"LW" => {
                state.width = number(value)?;
                if state.width < 0. {
                    return None;
                }
            }
            b"ML" => {
                state.miter = number(value)?;
                if state.miter < 1. {
                    return None;
                }
            }
            b"LC" | b"LJ" => {
                let n = value.as_i64().ok()?;
                if !(0..=2).contains(&n) {
                    return None;
                }
                if key == b"LC" {
                    state.cap = n;
                } else {
                    state.join = n;
                }
            }
            b"D" => {
                let values = value.as_array().ok()?;
                dash(inspector, page, values)?;
                // Conservador: tampoco se distingue aquí un patrón vacío.
                state.dashed = true;
            }
            // Sólo los nombres: una función de transferencia o un halftone propios
            // son datos ajenos que nadie inspecciona.
            b"TR" | b"TR2" | b"BG2" | b"UCR2" | b"HT" => {
                let name = value.as_name().ok()?;
                let identity = matches!(key.as_slice(), b"TR" | b"TR2") && name == b"Identity";
                if !identity && (name != b"Default" || key == b"TR") {
                    return None;
                }
            }
            b"RI" => intent(value)?,
            b"FL" => {
                if !(0. ..=100.).contains(&number(value)?) {
                    return None;
                }
            }
            b"SA" | b"OP" | b"op" | b"AIS" | b"TK" => {
                if !matches!(value, Object::Boolean(_)) {
                    return None;
                }
            }
            b"OPM" => {
                if !(0..=1).contains(&value.as_i64().ok()?) {
                    return None;
                }
            }
            b"SMask" => {
                if value.as_name().ok()? != b"None" {
                    return None;
                }
            }
            _ => return None,
        }
    }
    Some(())
}

pub(super) fn named_color<'a>(
    inspector: &mut Inspector<'a>,
    resources: &[&'a Dictionary],
    page: u32,
    name: &[u8],
    depth: usize,
) -> Option<ColorSpace> {
    inspector.check_depth(depth).ok()?;
    let (components, default): (usize, &[u8]) = match name {
        b"DeviceGray" => (1, b"DefaultGray"),
        b"DeviceRGB" => (3, b"DefaultRGB"),
        b"DeviceCMYK" => (4, b"DefaultCMYK"),
        b"Pattern" => return Some(ColorSpace::Pattern(0)),
        _ => {
            let value = inspector.resource(resources, b"ColorSpace", name, page)?;
            return color_object(inspector, resources, page, value, depth + 1);
        }
    };
    if let Some(value) = resources.first().and_then(|r| r.get(b"ColorSpace").ok()) {
        let map = inspector.deref_dict(value, Some(page))?;
        if let Ok(value) = map.get(default) {
            return match color_object(inspector, resources, page, value, depth + 1)? {
                ColorSpace::Simple(n) if n == components => Some(ColorSpace::Simple(n)),
                _ => None,
            };
        }
    }
    Some(ColorSpace::Simple(components))
}

fn color_object<'a>(
    inspector: &mut Inspector<'a>,
    resources: &[&'a Dictionary],
    page: u32,
    value: &'a Object,
    depth: usize,
) -> Option<ColorSpace> {
    inspector.check_depth(depth).ok()?;
    let value = inspector.deref(value, Some(page))?;
    if let Object::Name(name) = value {
        return named_color(inspector, resources, page, name, depth + 1);
    }
    let a = value.as_array().ok()?;
    let kind = inspector.deref(a.first()?, Some(page))?.as_name().ok()?;
    match kind {
        b"ICCBased" if a.len() == 2 => {
            let profile = inspector.deref(&a[1], Some(page))?.as_stream().ok()?;
            let n = inspector
                .deref(profile.dict.get(b"N").ok()?, Some(page))?
                .as_i64()
                .ok()?;
            let alternate: &[u8] = match n {
                1 => b"DeviceGray",
                3 => b"DeviceRGB",
                4 => b"DeviceCMYK",
                _ => return None,
            };
            // Sin Alternate, PDF define el Device* correspondiente a N.
            if let Ok(value) = profile.dict.get(b"Alternate") {
                if inspector.deref(value, Some(page))?.as_name().ok()? != alternate {
                    return None;
                }
            }
            Some(ColorSpace::Simple(n as usize))
        }
        b"Indexed" if a.len() == 4 => {
            let ColorSpace::Simple(n) = color_object(inspector, resources, page, &a[1], depth + 1)?
            else {
                return None;
            };
            let high = inspector.deref(&a[2], Some(page))?.as_i64().ok()?;
            if !(0..=255).contains(&high) {
                return None;
            }
            match inspector.deref(&a[3], Some(page))? {
                Object::String(bytes, _) if bytes.len() >= n * (high as usize + 1) => {}
                Object::Stream(_) => {}
                _ => return None,
            }
            Some(ColorSpace::Indexed)
        }
        b"Pattern" if a.len() == 1 => Some(ColorSpace::Pattern(0)),
        b"Pattern" if a.len() == 2 => {
            let ColorSpace::Simple(n) = color_object(inspector, resources, page, &a[1], depth + 1)?
            else {
                return None;
            };
            Some(ColorSpace::Pattern(n))
        }
        b"Separation" if a.len() == 4 => {
            inspector.deref(&a[1], Some(page))?.as_name().ok()?;
            Some(ColorSpace::Complex(1))
        }
        b"DeviceN" if matches!(a.len(), 4 | 5) => {
            let names = inspector.deref(&a[1], Some(page))?.as_array().ok()?;
            if names.is_empty() {
                return None;
            }
            for name in names {
                inspector.deref(name, Some(page))?.as_name().ok()?;
            }
            Some(ColorSpace::Complex(names.len()))
        }
        _ => None,
    }
}

pub(super) fn color_values<'a>(
    inspector: &mut Inspector<'a>,
    resources: &[&'a Dictionary],
    page: u32,
    color: ColorSpace,
    values: &[Object],
    pattern_allowed: bool,
) -> Option<()> {
    let n = color.components();
    if values.len() != n + usize::from(matches!(color, ColorSpace::Pattern(_))) {
        return None;
    }
    for value in &values[..n] {
        number(value)?;
    }
    if matches!(color, ColorSpace::Pattern(_)) {
        if !pattern_allowed {
            return None;
        }
        let pattern =
            inspector.resource(resources, b"Pattern", values.last()?.as_name().ok()?, page)?;
        let dict = match pattern {
            Object::Dictionary(dict) => dict,
            Object::Stream(stream) => &stream.dict,
            _ => return None,
        };
        let kind = inspector
            .deref(dict.get(b"PatternType").ok()?, Some(page))?
            .as_i64()
            .ok()?;
        match kind {
            1 => {
                let paint = inspector
                    .deref(dict.get(b"PaintType").ok()?, Some(page))?
                    .as_i64()
                    .ok()?;
                if paint != if n == 0 { 1 } else { 2 } {
                    return None;
                }
            }
            2 if n == 0 => {}
            _ => return None,
        }
    }
    Some(())
}
