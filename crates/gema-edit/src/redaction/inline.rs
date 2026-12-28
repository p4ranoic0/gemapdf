//! Las imágenes inline no sobreviven a recodificar el contenido con lopdf. Mientras
//! se censura las sustituye una marca `MP`, y al escribir vuelven con sus datos
//! exactos y un diccionario nuevo.
use lopdf::{content::Content, dictionary, Dictionary, Document, Object, Stream};
use std::{collections::BTreeMap, io::Read};

use super::{graphics, rebuild, touches};
use crate::images::parser::{self, Parsed};
use crate::options::BudgetMeter;
use crate::stream_read::read_page_content_bounded;
use crate::{EditError, EditOptions, TextRegion};

const MARK: &[u8] = b"GemaInline";

/// Imágenes apartadas de cada página, en el orden de sus marcas.
pub(super) type Images = BTreeMap<u32, Vec<Vec<u8>>>;

/// Contenido con marcas en vez de imágenes. `None` si alguna toca la región o no
/// se puede reconstruir, o si la página ya usaba la marca.
pub(super) fn set_aside(
    raw: &[u8],
    parsed: &Parsed,
    regions: &[&TextRegion],
) -> Option<(Vec<u8>, Vec<Vec<u8>>)> {
    let mut content = Vec::with_capacity(raw.len());
    let mut images = Vec::new();
    let mut from = 0;
    for image in parsed.invocations.iter().filter(|i| i.name.is_none()) {
        let b = image.ctm.bounds();
        if touches([b.x, b.y, b.x + b.width, b.y + b.height], regions, 1.) {
            return None;
        }
        content.extend_from_slice(&raw[from..image.span.start]);
        content.extend_from_slice(b"/GemaInline MP");
        let (dict, data) = image.inline.as_ref()?;
        images.push(rebuilt(dict, &raw[data.clone()])?);
        from = image.span.end;
    }
    content.extend_from_slice(&raw[from..]);
    let marks = Content::decode(&content).ok()?;
    let count = marks.operations.iter().filter(|op| is_mark(op)).count();
    (count == images.len()).then_some((content, images))
}

/// La imagen sin claves ni comentarios ajenos. `None` si lleva algo que no se sabe
/// comprobar o si sobran datos que ningún visor pintaría.
fn rebuilt(source: &Dictionary, data: &[u8]) -> Option<Vec<u8>> {
    let mut known = 0;
    let mut find = |short: &str, long: &str| {
        let value = source
            .get(short.as_bytes())
            .or_else(|_| source.get(long.as_bytes()));
        known += usize::from(value.is_ok());
        value.ok()
    };
    let mut out = b"BI".to_vec();
    let mut size = |short: &str, long: &str| {
        let value = usize::try_from(find(short, long)?.as_i64().ok()?).ok()?;
        out.extend(format!(" /{short} {value}").bytes());
        Some(value)
    };
    let (width, height) = (size("W", "Width")?, size("H", "Height")?);
    let bits = size("BPC", "BitsPerComponent");
    let mut mask = false;
    for (short, long) in [("IM", "ImageMask"), ("I", "Interpolate")] {
        if let Some(value) = find(short, long) {
            let value = value.as_bool().ok()?;
            mask |= value && short == "IM";
            out.extend(format!(" /{short} {value}").bytes());
        }
    }
    let components = match find("CS", "ColorSpace") {
        Some(color) => {
            let name = color.as_name().ok()?;
            let n = rebuild::device_components(name)?;
            out.extend(b" /CS /");
            out.extend(name);
            n
        }
        None => mask.then_some(1)?,
    };
    if let Some(decode) = find("D", "Decode") {
        out.extend(b" /D [");
        for value in decode.as_array().ok()? {
            out.extend(format!(" {}", graphics::number(value)?).bytes());
        }
        out.extend(b" ]");
    }
    if let Some(value) = find("Intent", "Intent") {
        graphics::intent(value)?;
        out.extend(b" /Intent /");
        out.extend(value.as_name().ok()?);
    }
    let mut predictor = 1;
    if let Some(parms) = find("DP", "DecodeParms") {
        out.extend(b" /DP <<");
        for (key, value) in parms.as_dict().ok()? {
            let value = value.as_i64().ok()?;
            if !rebuild::PARMS.contains(&&key[..]) {
                return None;
            }
            if key == b"Predictor" {
                predictor = value;
            }
            out.extend(b" /");
            out.extend(key);
            out.extend(format!(" {value}").bytes());
        }
        out.extend(b" >>");
    }
    let bits = if mask { 1 } else { bits? };
    let row = width
        .checked_mul(bits)?
        .checked_mul(components)?
        .div_ceil(8);
    // Los predictores PNG añaden un byte por fila.
    let expected = row
        .checked_add(usize::from(predictor >= 10))?
        .checked_mul(height)?;
    let decoded = match find("F", "Filter") {
        None => data.len(),
        Some(filter) => {
            let filter = match filter {
                Object::Array(items) if items.len() == 1 => &items[0],
                other => other,
            };
            if !matches!(filter.as_name().ok()?, b"Fl" | b"FlateDecode") {
                return None;
            }
            out.extend(b" /F /Fl");
            let limit = u64::try_from(expected).ok()?.checked_add(1)?;
            let mut reader = flate2::read::ZlibDecoder::new(data).take(limit);
            usize::try_from(std::io::copy(&mut reader, &mut std::io::sink()).ok()?).ok()?
        }
    };
    // La longitud (PDF 2.0) se omite; cualquier otra clave no se conoce.
    let length = usize::from(source.has(b"L")) + usize::from(source.has(b"Length"));
    if decoded != expected || known + length != source.len() {
        return None;
    }
    out.extend(b" ID ");
    out.extend(data);
    out.extend(b"\nEI");
    Some(out)
}

pub(super) fn is_mark(op: &lopdf::content::Operation) -> bool {
    op.operator == "MP" && matches!(op.operands.first(), Some(Object::Name(n)) if n == MARK)
}

/// Copia del PDF con las imágenes inline apartadas, sólo si hace falta. Gasta un
/// presupuesto propio: la inspección vuelve a leer y a cobrar cada página.
pub(super) fn prepare(
    doc: &Document,
    regions: &[TextRegion],
    opts: &EditOptions,
) -> Result<Option<(Vec<u8>, Images)>, EditError> {
    let mut meter = BudgetMeter::new(&opts.budget);
    let mut all = Images::new();
    let mut updates = Vec::new();
    for (number, id) in doc.get_pages() {
        let page = number - 1;
        let selected: Vec<_> = regions.iter().filter(|r| r.page == page).collect();
        if selected.is_empty() {
            continue;
        }
        // Lo ilegible lo rechaza después la inspección, con su motivo.
        let Ok(raw) = read_page_content_bounded(doc, id, opts, &mut meter) else {
            continue;
        };
        let Ok(parsed) = parser::parse(&raw, opts, &mut meter) else {
            continue;
        };
        if parsed.invocations.iter().all(|i| i.name.is_some()) {
            continue;
        }
        if let Some((content, images)) = set_aside(&raw, &parsed, &selected) {
            updates.push((id, content));
            all.insert(page, images);
        }
    }
    if updates.is_empty() {
        return Ok(None);
    }
    let mut doc = doc.clone();
    for (id, content) in updates {
        let stream = doc.add_object(Stream::new(dictionary! {}, content));
        doc.get_dictionary_mut(id)
            .map_err(|e| EditError::Parse(e.to_string()))?
            .set("Contents", stream);
    }
    let mut output = Vec::new();
    doc.save_to(&mut output)
        .map_err(|e| EditError::Io(e.to_string()))?;
    Ok(Some((output, all)))
}

/// Codifica el contenido y repone cada imagen.
pub(super) fn encode(content: Content, images: &[Vec<u8>]) -> Result<Vec<u8>, EditError> {
    let mut images = images.iter();
    let mut output = Vec::new();
    for chunk in content.operations.split_inclusive(is_mark) {
        let (operations, image) = match chunk.split_last() {
            Some((last, before)) if is_mark(last) => (before, images.next()),
            _ => (chunk, None),
        };
        let part = Content {
            operations: operations.to_vec(),
        };
        output.extend(part.encode().map_err(|e| EditError::Parse(e.to_string()))?);
        output.push(b'\n');
        if let Some(image) = image {
            output.extend_from_slice(image);
            output.push(b'\n');
        }
    }
    if images.next().is_some() {
        return Err(EditError::Parse("lost inline image".into()));
    }
    Ok(output)
}
