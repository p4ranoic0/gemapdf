//! Edición de invocaciones de imágenes sin recodificar sus streams.
mod clipping;
mod content;
pub(crate) mod geometry;
pub(crate) mod parser;
mod resources;
#[cfg(test)]
mod tests;
mod types;
pub use types::*;

use crate::inspect::Inspector;
use crate::options::BudgetMeter;
use crate::stream_read::StreamReadError;
use crate::{EditError, EditOptions, LimitKind};
use clipping::ImageClip;
use lopdf::{dictionary, Document, Object, ObjectId, Stream};
use parser::Invocation;
use std::collections::{BTreeMap, HashSet};

#[derive(Debug)]
pub(crate) enum Failure {
    Content,
    Budget(LimitKind),
}
impl From<LimitKind> for Failure {
    fn from(value: LimitKind) -> Self {
        Self::Budget(value)
    }
}
impl From<StreamReadError> for Failure {
    fn from(value: StreamReadError) -> Self {
        match value {
            StreamReadError::Budget(kind) => Self::Budget(kind),
            _ => Self::Content,
        }
    }
}
fn error(f: Failure) -> EditError {
    match f {
        Failure::Budget(kind) => EditError::LimitExceeded(kind),
        Failure::Content => EditError::Parse("unreadable or ambiguous image content".into()),
    }
}
fn load(input: &[u8], opts: &EditOptions) -> Result<Document, EditError> {
    if input.len() > opts.max_input_bytes {
        return Err(EditError::LimitExceeded(LimitKind::InputBytes));
    }
    Document::load_mem(input).map_err(|e| EditError::Parse(e.to_string()))
}

struct ImageInvocation {
    invocation: Invocation,
    object: Option<ObjectId>,
}

fn page_images(
    doc: &Document,
    page: ObjectId,
    raw: &[u8],
    opts: &EditOptions,
    meter: &mut BudgetMeter,
) -> Result<Vec<ImageInvocation>, Failure> {
    let resources = resources::page_resources(doc, page, meter)?;
    let mut images = Vec::new();
    for invocation in parser::parse(raw, opts, meter)?.invocations {
        let object = if let Some(name) = &invocation.name {
            let (id, stream) = resources::xobject(doc, resources, name, meter)?;
            match stream.dict.get(b"Subtype").and_then(Object::as_name) {
                Ok(b"Image") => Some(id),
                Ok(b"Form") | Ok(b"PS") => continue,
                _ => return Err(Failure::Content),
            }
        } else {
            None
        };
        images.push(ImageInvocation { invocation, object });
    }
    Ok(images)
}

/// Enumera imágenes del contenido directo de todas las páginas.
///
/// `rect` usa el mismo espacio que `TextRegion`: coordenadas de usuario sin
/// `/Rotate`, sin normalizar MediaBox/CropBox ni aplicar `/UserUnit`. Los
/// índices cuentan invocaciones (incluidas inline), no recursos únicos.
/// No recorre Form XObjects. Si el contenido de una página no se puede leer
/// o parsear sin ambigüedad, se omite toda esa página y se continúa con las
/// demás. El vector no incluye avisos sobre páginas omitidas; los números de
/// página conservan su valor original. Los límites de lectura usan `opts` y
/// su agotamiento sigue devolviendo `EditError::LimitExceeded`.
/// Inline admite datos crudos Gray/RGB/CMYK o máscara, y filtros únicos
/// Flate, ASCIIHex, ASCII85 y DCT. Otros filtros o espacios de color inline
/// cuya longitud no se pueda medir se rechazan como contenido no soportado.
/// Con clips explícitos, `rect` intersecta las cajas de sus paths y de la
/// imagen. Se admiten clips rectangulares compartidos que contienen toda la
/// imagen; moverla o escalarla exige mantener el destino dentro de ese clip.
/// Los demás clips requieren un grupo `q … Q` exclusivo de esa imagen.
/// Se omiten intersecciones vacías. Los índices conservan los ordinales de
/// las invocaciones omitidas.
pub fn list_images(input: &[u8], opts: &EditOptions) -> Result<Vec<PageImage>, EditError> {
    let doc = load(input, opts)?;
    if doc.is_encrypted() {
        return Err(EditError::Encrypted);
    }
    let mut meter = BudgetMeter::new(&opts.budget);
    let mut out = Vec::new();
    for (number, id) in doc.get_pages() {
        let images = content::read(&doc, id, opts, &mut meter)
            .and_then(|raw| page_images(&doc, id, &raw, opts, &mut meter));
        let images = match images {
            Ok(images) => images,
            Err(Failure::Content) => continue,
            Err(failure) => return Err(error(failure)),
        };
        for (index, image) in images.into_iter().enumerate() {
            let invocation = image.invocation;
            let Some(rect) = invocation.clip.visible(invocation.ctm) else {
                continue;
            };
            out.push(PageImage {
                page: number - 1,
                index: index as u32,
                name: invocation
                    .name
                    .as_ref()
                    .map(|n| String::from_utf8_lossy(n).into_owned()),
                rect,
                inline: invocation.name.is_none(),
            });
        }
    }
    Ok(out)
}

/// Mueve, escala o elimina imágenes por su índice en el PDF de entrada.
///
/// Cada página se parsea una vez y todos los índices se refieren a ese parse.
/// Una segunda edición de la misma invocación se rechaza como selección
/// obsoleta. El resto de los bytes descomprimidos de la página se conserva.
/// Los streams compartidos se separan antes de editar. Borrar no es una
/// redacción de todas las superficies: `bytes_removed` sólo es verdadero
/// cuando se pudo retirar el stream original y comprobar la eliminación del
/// objeto de imagen. Ante usos, referencias o contenido sin inspeccionar se
/// conserva el objeto y se informa `false`.
/// Los grupos con clip exclusivo se mueven completos y `expected` usa su
/// caja visible. Bajo un clip rectangular compartido que contiene la imagen
/// entera se transforma sólo la invocación, conservando el clip y exigiendo
/// que contenga también el destino. Los demás clips compartidos o con
/// intersección vacía devuelven `skipped_clipped`, también al borrar.
pub fn edit_images(
    input: &[u8],
    edits: &[ImageEdit],
    opts: &EditOptions,
) -> Result<ImageEditResult, EditError> {
    if edits.len() > opts.max_regions {
        return Err(EditError::LimitExceeded(LimitKind::Regions));
    }
    let mut doc = load(input, opts)?;
    let mut meter = BudgetMeter::new(&opts.budget);
    let mut inspector = Inspector::new(&doc, &mut meter);
    let signature = crate::signature::detect(&mut inspector);
    let mut report = ImageDocumentReport {
        schema_version: IMAGE_REPORT_SCHEMA_VERSION,
        modified: false,
        edits: edits
            .iter()
            .map(|e| ImageEditReport {
                page: e.page,
                index: e.index,
                status: ImageEditStatus::SkippedNotFound,
                bytes_removed: false,
            })
            .collect(),
        signature,
    };
    if doc.is_encrypted() {
        for r in &mut report.edits {
            r.status = ImageEditStatus::SkippedEncrypted;
        }
        return Ok(ImageEditResult {
            output: input.to_vec(),
            report,
        });
    }
    let pages = doc.get_pages();
    let mut grouped = BTreeMap::<u32, Vec<usize>>::new();
    for (i, e) in edits.iter().enumerate() {
        if !e.expected.valid() || e.target.is_some_and(|r| !r.valid()) {
            report.edits[i].status = ImageEditStatus::SkippedInvalidRect;
        } else {
            grouped.entry(e.page).or_default().push(i);
        }
    }
    let mut deleted = Vec::new();
    for (page, requests) in grouped {
        let Some(id) = page.checked_add(1).and_then(|n| pages.get(&n)).copied() else {
            continue;
        };
        let loaded = (|| -> Result<_, Failure> {
            let raw = content::read(&doc, id, opts, &mut meter)?;
            let images = page_images(&doc, id, &raw, opts, &mut meter)?;
            Ok((raw, images))
        })();
        let (raw, images) = match loaded {
            Ok(v) => v,
            Err(Failure::Budget(kind)) => return Err(EditError::LimitExceeded(kind)),
            Err(Failure::Content) => {
                for i in requests {
                    report.edits[i].status = ImageEditStatus::SkippedContent;
                }
                continue;
            }
        };
        let mut patches = BTreeMap::new();
        let mut selected = HashSet::new();
        let original_streams = content::streams(&doc, id, &mut meter).map_err(error)?;
        for i in requests {
            let edit = &edits[i];
            let Some(image) = images.get(edit.index as usize) else {
                continue;
            };
            let invocation = &image.invocation;
            let Some(visible) = invocation.clip.visible(invocation.ctm) else {
                report.edits[i].status = ImageEditStatus::SkippedClipped;
                continue;
            };
            let status = if visible.stale(edit.expected) || selected.contains(&edit.index) {
                ImageEditStatus::SkippedStaleSelection
            } else {
                let replacement = if let Some(target) = edit.target {
                    if let ImageClip::Contained(bounds) = invocation.clip {
                        if !bounds.contains(target) {
                            report.edits[i].status = ImageEditStatus::SkippedClipped;
                            continue;
                        }
                    }
                    let ctm = match invocation.clip {
                        ImageClip::Group { ctm, .. } => ctm,
                        _ => invocation.ctm,
                    };
                    let Some(matrix) = ctm.mapping_rect(visible, target) else {
                        report.edits[i].status = ImageEditStatus::SkippedSingularMatrix;
                        continue;
                    };
                    let [a, b, c, d, e, f] = matrix.0;
                    if let ImageClip::Group { insert, .. } = invocation.clip {
                        let bytes = format!("\n{a} {b} {c} {d} {e} {f} cm\n").into_bytes();
                        patches.insert(insert, (insert, bytes));
                        selected.insert(edit.index);
                        report.edits[i].status = ImageEditStatus::Applied;
                        continue;
                    }
                    // Display de f64 en Rust escribe decimal, sin exponente PDF.
                    let mut bytes = format!("\nq {a} {b} {c} {d} {e} {f} cm\n").into_bytes();
                    bytes.extend_from_slice(&raw[invocation.span.clone()]);
                    bytes.extend_from_slice(b"\nQ\n");
                    bytes
                } else {
                    deleted.push((
                        i,
                        image.object,
                        original_streams.clone(),
                        image
                            .object
                            .is_none()
                            .then(|| raw[invocation.span.clone()].to_vec()),
                    ));
                    b"\n".to_vec()
                };
                selected.insert(edit.index);
                patches.insert(invocation.span.start, (invocation.span.end, replacement));
                ImageEditStatus::Applied
            };
            report.edits[i].status = status;
        }
        if patches.is_empty() {
            continue;
        }
        let mut output = Vec::new();
        let mut cursor = 0;
        for (start, (end, replacement)) in patches {
            output.extend_from_slice(&raw[cursor..start]);
            output.extend_from_slice(&replacement);
            cursor = end;
        }
        output.extend_from_slice(&raw[cursor..]);
        let contents = doc.add_object(Stream::new(dictionary! {}, output));
        doc.get_dictionary_mut(id)
            .map_err(|e| EditError::Parse(e.to_string()))?
            .set("Contents", contents);
        report.modified = true;
    }
    if !report.modified {
        return Ok(ImageEditResult {
            output: input.to_vec(),
            report,
        });
    }
    // No deja copias de los antiguos streams, pero respeta los compartidos.
    // prune_objects también retira arrays Contents indirectos ya sin uso.
    doc.prune_objects();
    let candidates: HashSet<_> = deleted.iter().filter_map(|(_, id, _, _)| *id).collect();
    let inspect_inline = deleted.iter().any(|(_, _, _, inline)| inline.is_some());
    let (removed, remaining_inline) =
        resources::remove_unused_images(&mut doc, &candidates, inspect_inline, opts, &mut meter);
    for (i, object, streams, inline) in deleted {
        report.edits[i].bytes_removed = match object {
            Some(id) => removed.contains(&id),
            None => {
                streams.iter().all(|id| !doc.objects.contains_key(id))
                    && remaining_inline
                        .as_ref()
                        .zip(inline.as_ref())
                        .is_some_and(|(remaining, original)| !remaining.contains(original))
            }
        };
    }
    let mut output = Vec::new();
    doc.save_to(&mut output)
        .map_err(|e| EditError::Io(e.to_string()))?;
    Ok(ImageEditResult { output, report })
}
