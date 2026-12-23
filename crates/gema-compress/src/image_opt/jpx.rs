//! `/JPXDecode` (JPEG 2000) con `gema-jpx`, el decodificador propio.
//!
//! Sólo se decodifica cuando el diccionario PDF no cambia nada de lo que dice
//! el codestream: sin `/Decode`, sin alfa en el codestream (`/SMaskInData`), con
//! un espacio de color ausente, RGB, gris, CMYK o ICC del mismo número de componentes,
//! y con `/Width` y `/Height` iguales a los del codestream. Lo demás, igual que lo
//! que `gema-jpx` no soporta, se conserva intacto con el motivo `jpx`.
use lopdf::{Document, Object, Stream};

use super::colorspace::cmyk_buffer_to_rgb;

pub(crate) enum Jpx {
    Decoded {
        image: image::DynamicImage,
        /// Se decodificó a una resolución reducida (`discard_levels` > 0).
        reduced: bool,
    },
    Unsupported,
    Memory {
        estimated_bytes: u64,
        limit: u64,
    },
}

/// Bytes de trabajo por píxel de `gema-jpx` con hasta cuatro componentes: un
/// plano `f32` por componente más la salida intercalada (4·4 + 4).
const WORKING_BYTES_PER_PIXEL: u64 = 20;

/// Máximo de niveles de resolución que se descartan al decodificar.
const MAX_DISCARD: u8 = 5;

/// Cuántos niveles de la ondícula se pueden descartar sin quedar por debajo
/// del tamaño al que el downsampling va a llevar la imagen: cada nivel divide
/// el DPI efectivo por dos, y el resultado debe seguir sobre el objetivo con el
/// mismo margen del 5 % que usa el downsampling. Sin DPI efectivo, ninguno.
pub(crate) fn discard_levels(effective_dpi: Option<f32>, target_dpi: u32) -> u8 {
    let Some(dpi) = effective_dpi.filter(|d| d.is_finite() && *d > 0.0) else {
        return 0;
    };
    let floor = target_dpi as f32 * 1.05;
    let mut n = 0;
    while n < MAX_DISCARD && dpi / f32::from(2u8 << n) >= floor {
        n += 1;
    }
    n
}

fn sole_filter_is_jpx(stream: &Stream) -> bool {
    match stream.dict.get(b"Filter") {
        Ok(Object::Name(name)) => name == b"JPXDecode",
        Ok(Object::Array(items)) => {
            items.len() == 1 && items[0].as_name().is_ok_and(|n| n == b"JPXDecode")
        }
        _ => false,
    }
}

fn resolve<'a>(doc: &'a Document, object: &'a Object) -> Option<&'a Object> {
    match object {
        Object::Reference(id) => doc.get_object(*id).ok(),
        other => Some(other),
    }
}

/// Componentes que exige el `/ColorSpace` del diccionario: `Some(None)` si no
/// hay (manda el codestream), `None` si es uno que no modelamos.
fn expected_components(doc: &Document, stream: &Stream) -> Option<Option<u8>> {
    let Ok(value) = stream.dict.get(b"ColorSpace") else {
        return Some(None);
    };
    match resolve(doc, value)? {
        Object::Name(name) => match name.as_slice() {
            b"DeviceRGB" | b"RGB" => Some(Some(3)),
            b"DeviceGray" | b"G" => Some(Some(1)),
            b"DeviceCMYK" | b"CMYK" => Some(Some(4)),
            _ => None,
        },
        Object::Array(items) => {
            let [head, profile] = items.as_slice() else {
                return None;
            };
            if head.as_name().ok()? != b"ICCBased" {
                return None;
            }
            let n = resolve(doc, profile)?
                .as_stream()
                .ok()?
                .dict
                .get(b"N")
                .ok()?
                .as_i64()
                .ok()?;
            match n {
                1 => Some(Some(1)),
                3 => Some(Some(3)),
                4 => Some(Some(4)),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Decodifica una imagen `/JPXDecode` de `width`×`height` (las del diccionario)
/// descartando `discard` niveles si el codestream los tiene.
pub(crate) fn decode(
    doc: &Document,
    stream: &Stream,
    width: u32,
    height: u32,
    discard: u8,
    max_image_bytes: Option<u64>,
) -> Jpx {
    if !sole_filter_is_jpx(stream)
        || stream.dict.has(b"Decode")
        || stream
            .dict
            .get(b"SMaskInData")
            .is_ok_and(|v| v.as_i64().map_or(true, |n| n != 0))
    {
        return Jpx::Unsupported;
    }
    let Some(expected) = expected_components(doc, stream) else {
        return Jpx::Unsupported;
    };
    let mut discard = discard.min(MAX_DISCARD);
    loop {
        let (w, h) = (width.div_ceil(1 << discard), height.div_ceil(1 << discard));
        let pixels = u64::from(w) * u64::from(h);
        let estimated_bytes = pixels.saturating_mul(WORKING_BYTES_PER_PIXEL);
        let mut opts = gema_jpx::DecodeOptions {
            discard_levels: discard,
            ..Default::default()
        };
        if let Some(limit) = max_image_bytes {
            if estimated_bytes > limit {
                return Jpx::Memory {
                    estimated_bytes,
                    limit,
                };
            }
            // El límite de memoria es el de la salida reducida, ya comprobado; a
            // la cabecera sólo se le exige no pasar del tamaño del diccionario.
            opts.limits.max_pixels = opts
                .limits
                .max_pixels
                .min(u64::from(width) * u64::from(height));
        }
        match gema_jpx::decode(&stream.content, &opts) {
            Ok(img) => {
                if (img.width, img.height) != (w, h)
                    || expected.is_some_and(|n| n != img.components)
                {
                    return Jpx::Unsupported;
                }
                let image = match img.components {
                    1 => image::GrayImage::from_raw(w, h, img.samples)
                        .map(image::DynamicImage::ImageLuma8),
                    3 => image::RgbImage::from_raw(w, h, img.samples)
                        .map(image::DynamicImage::ImageRgb8),
                    4 => cmyk_buffer_to_rgb(w, h, &img.samples),
                    _ => None,
                };
                return match image {
                    Some(image) => Jpx::Decoded {
                        image,
                        reduced: discard > 0,
                    },
                    None => Jpx::Unsupported,
                };
            }
            // Un codestream con menos niveles que los pedidos: a resolución completa.
            Err(_) if discard > 0 => discard = 0,
            Err(_) => return Jpx::Unsupported,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::discard_levels;

    #[test]
    fn discard_keeps_resolution_above_target() {
        // 600/4 = 150 ≥ 75,6 pero 600/8 = 75 < 75,6.
        assert_eq!(discard_levels(Some(600.0), 72), 2);
        assert_eq!(discard_levels(Some(300.0), 150), 0);
        assert_eq!(discard_levels(Some(316.0), 150), 1);
        assert_eq!(discard_levels(Some(100_000.0), 72), 5);
        assert_eq!(discard_levels(None, 72), 0);
        assert_eq!(discard_levels(Some(f32::NAN), 72), 0);
        assert_eq!(discard_levels(Some(-1.0), 72), 0);
    }
}
