//! Aplanado de firmas/sellos visibles al contenido de página (política Flatten).
//!
//! Convierte widgets de firma visibles con V o pintura en AP/N en contenido horneado:
//! pinta la apariencia en el content stream con la matriz que mapea el `/BBox`
//! (tras su `/Matrix`) al `/Rect` del widget (PDF 32000 §12.5.5), quita el widget
//! de `/Annots` y de `/Fields`; conserva `/AcroForm` mientras queden campos. Así el
//! resultado es visible en Acrobat, que si no regeneraría los campos en blanco.
//! Las imágenes de la firma NO se tocan: el skip-set de `signatures.rs` las cubre.
//!
//! No entra en pánico sobre datos del documento (`.ok()`/`.and_then`).

use std::collections::HashMap;

use lopdf::content::{Content, Operation};
use lopdf::{Dictionary, Document, Object, ObjectId, Stream};

use crate::geometry::Matrix;
use crate::signatures::{is_signature_widget, page_annotations};

/// Un aplanado pendiente: qué apariencia pintar en qué página con qué matriz, y
/// qué anotación remover después.
struct FlattenOp {
    page_id: ObjectId,
    annot_id: ObjectId,
    form_id: ObjectId,
    a: Matrix,
}

/// Aplana todas las firmas visibles del documento. Devuelve cuántas aplanó.
/// Fase 1 (solo lectura) recolecta; fase 2 muta.
pub(crate) fn flatten_signatures(doc: &mut Document) -> usize {
    let ops = collect_flatten_ops(doc);
    if ops.is_empty() {
        return 0;
    }
    // Añade cada apariencia como XObject de su página y acumula sus operaciones de
    // dibujo AGRUPADAS por página, para envolver el contenido existente en q/Q una
    // sola vez por página (ver `wrap_page_content`).
    let mut draw_by_page: HashMap<ObjectId, Vec<Operation>> = HashMap::new();
    let mut per_page_remove: HashMap<ObjectId, Vec<ObjectId>> = HashMap::new();
    let mut page_order: Vec<ObjectId> = Vec::new();
    for op in &ops {
        let Some(mut resources) = page_resources(doc, op.page_id) else {
            continue;
        };
        let mut objects = match resources.get(b"XObject") {
            Ok(value) => match doc
                .dereference(value)
                .ok()
                .and_then(|(_, o)| o.as_dict().ok())
            {
                Some(dict) => dict.clone(),
                None => continue,
            },
            Err(_) => Dictionary::new(),
        };
        let name = (0..=objects.len())
            .map(|n| format!("GemaFlat{n}"))
            .find(|name| !objects.has(name.as_bytes()))
            .expect("hay un nombre libre");
        objects.set(name.as_bytes(), op.form_id);
        resources.set("XObject", objects);
        let Ok(page) = doc.get_dictionary_mut(op.page_id) else {
            continue;
        };
        page.set("Resources", resources);
        let m = &op.a;
        let entry = draw_by_page.entry(op.page_id).or_default();
        if entry.is_empty() {
            page_order.push(op.page_id);
        }
        entry.push(Operation::new("q", vec![]));
        entry.push(Operation::new(
            "cm",
            vec![
                Object::Real(m.a),
                Object::Real(m.b),
                Object::Real(m.c),
                Object::Real(m.d),
                Object::Real(m.e),
                Object::Real(m.f),
            ],
        ));
        entry.push(Operation::new("Do", vec![Object::Name(name.into_bytes())]));
        entry.push(Operation::new("Q", vec![]));
        per_page_remove
            .entry(op.page_id)
            .or_default()
            .push(op.annot_id);
    }
    let flattened: usize = per_page_remove.values().map(|v| v.len()).sum();
    // Inyecta el dibujo por página envolviendo el contenido existente en q/Q.
    for page_id in &page_order {
        if let Some(operations) = draw_by_page.remove(page_id) {
            wrap_page_content(doc, *page_id, operations);
        }
    }
    for (page_id, remove_ids) in &per_page_remove {
        remove_annots(doc, *page_id, remove_ids);
    }
    if flattened > 0 {
        let removed: Vec<_> = per_page_remove.values().flatten().copied().collect();
        remove_fields(doc, &removed);
    }
    flattened
}

// Resources se hereda como un diccionario completo; las copias evitan mutar
// recursos compartidos por otras páginas (también el subdiccionario XObject).
fn page_resources(doc: &Document, page: ObjectId) -> Option<Dictionary> {
    let mut id = page;
    let mut seen = Vec::new();
    while seen.len() < 64 && !seen.contains(&id) {
        seen.push(id);
        let dict = doc.get_dictionary(id).ok()?;
        if let Ok(value) = dict.get(b"Resources") {
            return doc.dereference(value).ok()?.1.as_dict().ok().cloned();
        }
        match dict.get(b"Parent") {
            Ok(parent) => id = parent.as_reference().ok()?,
            Err(_) => return Some(Dictionary::new()),
        }
    }
    None
}

fn field_value<'a>(doc: &'a Document, annot: &'a Dictionary) -> Option<&'a Object> {
    let mut current = annot;
    let mut seen = Vec::new();
    loop {
        if let Ok(value) = current.get(b"V") {
            return doc.dereference(value).ok().map(|(_, v)| v);
        }
        let parent = current.get(b"Parent").ok()?.as_reference().ok()?;
        if seen.len() >= 64 || seen.contains(&parent) {
            return None;
        }
        seen.push(parent);
        current = doc.get_dictionary(parent).ok()?;
    }
}

fn remove_fields(doc: &mut Document, removed: &[ObjectId]) {
    let Some(acro_object) = doc
        .catalog()
        .ok()
        .and_then(|d| d.get(b"AcroForm").ok())
        .cloned()
    else {
        return;
    };
    let Some(mut acro) = doc
        .dereference(&acro_object)
        .ok()
        .and_then(|(_, o)| o.as_dict().ok())
        .cloned()
    else {
        return;
    };
    let Some(fields) = acro
        .get(b"Fields")
        .ok()
        .and_then(|o| doc.dereference(o).ok())
        .and_then(|(_, o)| o.as_array().ok())
        .cloned()
    else {
        return;
    };
    let fields: Vec<_> = fields
        .into_iter()
        .filter_map(|f| prune_field(doc, f, removed, &mut Vec::new()))
        .collect();
    if fields.is_empty() {
        if let Ok(catalog) = doc.catalog_mut() {
            catalog.remove(b"AcroForm");
        }
    } else {
        acro.set("Fields", fields);
        match acro_object {
            Object::Reference(id) => {
                if let Ok(value) = doc.get_object_mut(id) {
                    *value = Object::Dictionary(acro);
                }
            }
            _ => {
                if let Ok(catalog) = doc.catalog_mut() {
                    catalog.set("AcroForm", acro);
                }
            }
        }
    }
}

fn prune_field(
    doc: &mut Document,
    field: Object,
    removed: &[ObjectId],
    path: &mut Vec<ObjectId>,
) -> Option<Object> {
    let id = field.as_reference().ok();
    if id.is_some_and(|id| removed.contains(&id)) {
        return None;
    }
    if path.len() >= 64 || id.is_some_and(|id| path.contains(&id)) {
        return Some(field);
    }
    let Some(mut dict) = doc
        .dereference(&field)
        .ok()
        .and_then(|(_, o)| o.as_dict().ok())
        .cloned()
    else {
        return Some(field);
    };
    let kids = dict
        .get(b"Kids")
        .ok()
        .and_then(|o| doc.dereference(o).ok())
        .and_then(|(_, o)| o.as_array().ok())
        .cloned();
    if let Some(kids) = kids {
        let had_kids = !kids.is_empty();
        if let Some(id) = id {
            path.push(id);
        }
        let kids: Vec<_> = kids
            .into_iter()
            .filter_map(|k| prune_field(doc, k, removed, path))
            .collect();
        if id.is_some() {
            path.pop();
        }
        if had_kids && kids.is_empty() {
            return None;
        }
        dict.set("Kids", kids);
        if let Some(id) = id {
            if let Ok(object) = doc.get_object_mut(id) {
                *object = Object::Dictionary(dict);
            }
        } else {
            return Some(Object::Dictionary(dict));
        }
    }
    Some(field)
}

/// Envuelve el contenido existente de la página en `q`/`Q` y anexa las
/// operaciones `draw` (que dibujan las firmas horneadas). El `q` inicial guarda
/// el estado gráfico por defecto; el `Q` lo restaura ANTES de dibujar, anulando
/// cualquier `cm` de nivel superior que la página dejara activo sin restaurar
/// (p.ej. un volteo vertical `d<0` típico de escaneados). Sin este reset, la
/// firma horneada heredaría ese CTM y saldría de cabeza / desplazada. Para
/// páginas ya balanceadas a identidad el envoltorio no tiene efecto visible.
fn wrap_page_content(doc: &mut Document, page_id: ObjectId, draw: Vec<Operation>) {
    let Ok(draw_bytes) = (Content { operations: draw }).encode() else {
        return;
    };
    let existing = doc.get_page_contents(page_id);
    let head_id = doc.add_object(Stream::new(Dictionary::new(), b"q\n".to_vec()));
    let mut tail = b"\nQ\n".to_vec();
    tail.extend_from_slice(&draw_bytes);
    tail.push(b'\n');
    let tail_id = doc.add_object(Stream::new(Dictionary::new(), tail));
    let mut contents: Vec<Object> = Vec::with_capacity(existing.len() + 2);
    contents.push(Object::Reference(head_id));
    contents.extend(existing.into_iter().map(Object::Reference));
    contents.push(Object::Reference(tail_id));
    if let Ok(page) = doc.get_dictionary_mut(page_id) {
        page.set("Contents", Object::Array(contents));
    }
}

/// Fase 1: recorre páginas/anotaciones (solo lectura) y arma la lista de
/// aplanados con su matriz ya calculada.
fn collect_flatten_ops(doc: &Document) -> Vec<FlattenOp> {
    let mut out = Vec::new();
    for (_, page_id) in doc.get_pages() {
        let Some(annots) = page_annotations(doc, page_id) else {
            continue;
        };
        for annot_obj in annots {
            let Ok(annot_id) = annot_obj.as_reference() else {
                continue;
            };
            let Ok(annot) = doc.get_dictionary(annot_id) else {
                continue;
            };
            let visible = match annot.get(b"F") {
                Ok(value) => value.as_i64().is_ok_and(|flags| flags & (1 | 2 | 32) == 0),
                Err(_) => true,
            };
            let signed = field_value(doc, annot).is_some_and(|v| !matches!(v, Object::Null));
            if !is_signature_widget(doc, annot) || !visible {
                continue;
            }
            let Some((form_id, bbox, matrix)) = appearance_form(doc, annot) else {
                continue;
            };
            if !signed && !appearance_paints(doc, form_id) {
                continue;
            }
            let Some(rect) = read_num_array4(annot.get(b"Rect").ok(), doc) else {
                continue;
            };
            if bbox.iter().chain(&rect).any(|n| !n.is_finite())
                || rect[0] == rect[2]
                || rect[1] == rect[3]
                || bbox[0] == bbox[2]
                || bbox[1] == bbox[3]
            {
                continue;
            }
            let a = compute_flatten_matrix(&bbox, &matrix, &rect);
            if [
                a.a, a.b, a.c, a.d, a.e, a.f, matrix.a, matrix.b, matrix.c, matrix.d, matrix.e,
                matrix.f,
            ]
            .iter()
            .any(|n| !n.is_finite())
                || matrix.a * matrix.d - matrix.b * matrix.c == 0.
            {
                continue;
            }
            out.push(FlattenOp {
                page_id,
                annot_id,
                form_id,
                a,
            });
        }
    }
    out
}

// Las fusiones suelen conservar AP pero perder V. Se inspecciona sólo el
// estado activo; ante datos ilegibles o límites se conserva la pintura aplanando.
fn appearance_paints(doc: &Document, form: ObjectId) -> bool {
    form_paints(doc, form, &mut Vec::new(), &mut (8 * 1024 * 1024))
}

fn form_paints(
    doc: &Document,
    id: ObjectId,
    path: &mut Vec<ObjectId>,
    work_left: &mut usize,
) -> bool {
    use std::io::Read;
    if path.len() >= 32 || path.contains(&id) || *work_left < 256 {
        return true;
    }
    *work_left -= 256;
    path.push(id);
    let Ok(stream) = doc.get_object(id).and_then(Object::as_stream) else {
        return true;
    };
    let cap = (*work_left).min(1024 * 1024);
    let bytes =
        match stream.dict.get(b"Filter") {
            Err(_) if stream.content.len() <= cap => stream.content.clone(),
            Ok(_)
                if stream.filters().ok().is_some_and(|f| {
                    f == [b"FlateDecode".as_slice()] || f == [b"Fl".as_slice()]
                }) && !stream.dict.has(b"DecodeParms") =>
            {
                let mut bytes = Vec::new();
                if flate2::read::ZlibDecoder::new(stream.content.as_slice())
                    .take(cap as u64 + 1)
                    .read_to_end(&mut bytes)
                    .is_err()
                    || bytes.len() > cap
                {
                    return true;
                }
                bytes
            }
            _ => return true,
        };
    *work_left -= bytes.len();
    let Ok(content) = Content::decode(&bytes) else {
        return true;
    };
    for op in content.operations {
        match op.operator.as_str() {
            "S" | "s" | "f" | "F" | "f*" | "B" | "B*" | "b" | "b*" | "sh" | "BI" | "EI" => {
                return true
            }
            "Tj" | "'" | "\"" => {
                if op
                    .operands
                    .last()
                    .and_then(|o| o.as_str().ok())
                    .is_none_or(|s| !s.is_empty())
                {
                    return true;
                }
            }
            "TJ" => {
                if op
                    .operands
                    .first()
                    .and_then(|o| o.as_array().ok())
                    .is_none_or(|items| {
                        items
                            .iter()
                            .any(|o| matches!(o, Object::String(b, _) if !b.is_empty()))
                    })
                {
                    return true;
                }
            }
            "Do" => {
                let object = op
                    .operands
                    .first()
                    .and_then(|o| o.as_name().ok())
                    .and_then(|name| {
                        stream
                            .dict
                            .get(b"Resources")
                            .ok()
                            .and_then(|o| doc.dereference(o).ok())
                            .and_then(|(_, o)| o.as_dict().ok())
                            .and_then(|d| d.get(b"XObject").ok())
                            .and_then(|o| doc.dereference(o).ok())
                            .and_then(|(_, o)| o.as_dict().ok())
                            .and_then(|d| d.get(name).ok())
                            .and_then(|o| doc.dereference(o).ok())
                    });
                match object {
                    Some((Some(child), Object::Stream(s)))
                        if s.dict.get(b"Subtype").and_then(Object::as_name).ok()
                            == Some(b"Form") =>
                    {
                        if form_paints(doc, child, path, work_left) {
                            return true;
                        }
                    }
                    _ => return true,
                }
            }
            _ => {}
        }
    }
    path.pop();
    false
}

/// Resuelve `/AP → /N` a un Form XObject: (id, BBox, Matrix). Maneja el caso
/// directo (stream) y el dict de estados (selecciona exactamente /AS).
fn appearance_form(
    doc: &Document,
    annot: &lopdf::Dictionary,
) -> Option<(ObjectId, [f32; 4], Matrix)> {
    let ap = annot.get(b"AP").ok()?;
    let (_, ap) = doc.dereference(ap).ok()?;
    let ap = ap.as_dict().ok()?;
    let n = ap.get(b"N").ok()?;
    let (n_id, n_resolved) = doc.dereference(n).ok()?;
    let form_id = match n_resolved {
        Object::Stream(_) => n_id?,
        Object::Dictionary(states) => {
            let state = annot.get(b"AS").ok()?.as_name().ok()?;
            let (id, resolved) = doc.dereference(states.get(state).ok()?).ok()?;
            if !matches!(resolved, Object::Stream(_)) {
                return None;
            }
            id?
        }
        _ => return None,
    };
    let stream = doc.get_object(form_id).ok()?.as_stream().ok()?;
    let bbox = read_num_array4(stream.dict.get(b"BBox").ok(), doc)?;
    let matrix = match stream.dict.get(b"Matrix").ok() {
        Some(m) => read_matrix(m, doc)?,
        None => Matrix::IDENTITY,
    };
    Some((form_id, bbox, matrix))
}

fn num(o: &Object) -> Option<f32> {
    o.as_f32()
        .ok()
        .or_else(|| o.as_i64().ok().map(|i| i as f32))
}

fn read_num_array4(o: Option<&Object>, doc: &Document) -> Option<[f32; 4]> {
    let (_, resolved) = doc.dereference(o?).ok()?;
    let arr = resolved.as_array().ok()?;
    if arr.len() < 4 {
        return None;
    }
    Some([num(&arr[0])?, num(&arr[1])?, num(&arr[2])?, num(&arr[3])?])
}

fn read_matrix(o: &Object, doc: &Document) -> Option<Matrix> {
    let (_, resolved) = doc.dereference(o).ok()?;
    let arr = resolved.as_array().ok()?;
    if arr.len() < 6 {
        return None;
    }
    Some(Matrix {
        a: num(&arr[0])?,
        b: num(&arr[1])?,
        c: num(&arr[2])?,
        d: num(&arr[3])?,
        e: num(&arr[4])?,
        f: num(&arr[5])?,
    })
}

/// Aplica una Matrix (convención fila `[x y 1]·M`) a un punto.
fn apply(m: &Matrix, x: f32, y: f32) -> (f32, f32) {
    (m.a * x + m.c * y + m.e, m.b * x + m.d * y + m.f)
}

/// Matriz que mapea el BBox (tras Matrix) al Rect (PDF 32000 §12.5.5).
fn compute_flatten_matrix(bbox: &[f32; 4], matrix: &Matrix, rect: &[f32; 4]) -> Matrix {
    let corners = [
        apply(matrix, bbox[0], bbox[1]),
        apply(matrix, bbox[2], bbox[1]),
        apply(matrix, bbox[2], bbox[3]),
        apply(matrix, bbox[0], bbox[3]),
    ];
    let tx0 = corners.iter().map(|p| p.0).fold(f32::INFINITY, f32::min);
    let tx1 = corners
        .iter()
        .map(|p| p.0)
        .fold(f32::NEG_INFINITY, f32::max);
    let ty0 = corners.iter().map(|p| p.1).fold(f32::INFINITY, f32::min);
    let ty1 = corners
        .iter()
        .map(|p| p.1)
        .fold(f32::NEG_INFINITY, f32::max);
    let rx0 = rect[0].min(rect[2]);
    let rx1 = rect[0].max(rect[2]);
    let ry0 = rect[1].min(rect[3]);
    let ry1 = rect[1].max(rect[3]);
    let tw = tx1 - tx0;
    let th = ty1 - ty0;
    let sx = if tw.abs() > f32::EPSILON {
        (rx1 - rx0) / tw
    } else {
        1.0
    };
    let sy = if th.abs() > f32::EPSILON {
        (ry1 - ry0) / th
    } else {
        1.0
    };
    Matrix {
        a: sx,
        b: 0.0,
        c: 0.0,
        d: sy,
        e: rx0 - sx * tx0,
        f: ry0 - sy * ty0,
    }
}

/// Quita del array `/Annots` de la página las anotaciones con id en `remove`.
fn remove_annots(doc: &mut Document, page_id: ObjectId, remove: &[ObjectId]) {
    let annots = match doc
        .get_dictionary(page_id)
        .ok()
        .and_then(|p| p.get(b"Annots").ok().cloned())
    {
        Some(x) => x,
        None => return,
    };
    match annots {
        Object::Array(arr) => {
            let filtered = filter_annots(arr, remove);
            if let Ok(page) = doc.get_dictionary_mut(page_id) {
                page.set("Annots", Object::Array(filtered));
            }
        }
        Object::Reference(arr_id) => {
            if let Ok(Object::Array(arr)) = doc.get_object(arr_id).cloned() {
                let filtered = filter_annots(arr, remove);
                if let Ok(obj) = doc.get_object_mut(arr_id) {
                    *obj = Object::Array(filtered);
                }
            }
        }
        _ => {}
    }
}

fn filter_annots(arr: Vec<Object>, remove: &[ObjectId]) -> Vec<Object> {
    arr.into_iter()
        .filter(|o| {
            o.as_reference()
                .map(|id| !remove.contains(&id))
                .unwrap_or(true)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::{dictionary, Stream};

    /// Doc con 1 página + 1 widget de firma (FT=Sig) cuyo `/AP/N` es un Form
    /// XObject (BBox [0 0 100 50]) con una imagen. AcroForm con NeedAppearances.
    /// Devuelve (doc, page_id, img_id).
    fn doc_with_signature() -> (Document, ObjectId, ObjectId) {
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let img_id = doc.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Image", "Width" => 10, "Height" => 10,
                "BitsPerComponent" => 8, "ColorSpace" => "DeviceGray",
            },
            vec![0u8; 100],
        ));
        let form_id = doc.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Form",
                "BBox" => vec![0.into(), 0.into(), 100.into(), 50.into()],
                "Resources" => dictionary! { "XObject" => dictionary! { "Im0" => img_id } },
            },
            b"q /Im0 Do Q".to_vec(),
        ));
        let annot_id = doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "Widget", "FT" => "Sig",
            "Rect" => vec![100.into(), 700.into(), 300.into(), 750.into()],
            "AP" => dictionary! { "N" => form_id },
        });
        let content_id = doc.add_object(Stream::new(dictionary! {}, b"BT ET".to_vec()));
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages_id, "Contents" => content_id,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "Annots" => vec![annot_id.into()],
            "Resources" => dictionary! {},
        });
        doc.objects.insert(
            pages_id,
            Object::Dictionary(dictionary! {
                "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1,
            }),
        );
        let acro_id = doc.add_object(dictionary! {
            "Fields" => vec![annot_id.into()], "NeedAppearances" => true, "SigFlags" => 3,
        });
        let catalog_id = doc.add_object(
            dictionary! { "Type" => "Catalog", "Pages" => pages_id, "AcroForm" => acro_id },
        );
        doc.trailer.set("Root", catalog_id);
        (doc, page_id, img_id)
    }

    fn signed_doc() -> (Document, ObjectId, ObjectId) {
        let (mut doc, page, image) = doc_with_signature();
        let annot = doc
            .get_dictionary(page)
            .unwrap()
            .get(b"Annots")
            .unwrap()
            .as_array()
            .unwrap()[0]
            .as_reference()
            .unwrap();
        doc.get_dictionary_mut(annot).unwrap().set("V", lopdf::dictionary! { "Type" => "Sig", "Contents" => Object::string_literal("signed fixture") });
        (doc, page, image)
    }

    #[test]
    fn review_8_materializes_inherited_resources() {
        let (mut doc, page, _) = signed_doc();
        let parent = doc
            .get_dictionary(page)
            .unwrap()
            .get(b"Parent")
            .unwrap()
            .as_reference()
            .unwrap();
        doc.get_dictionary_mut(page).unwrap().remove(b"Resources");
        doc.get_dictionary_mut(parent).unwrap().set("Resources", dictionary! { "Font" => dictionary! { "F1" => dictionary! { "BaseFont" => "Helvetica" } } });
        assert_eq!(flatten_signatures(&mut doc), 1);
        let resources = doc
            .get_dictionary(page)
            .unwrap()
            .get(b"Resources")
            .unwrap()
            .as_dict()
            .unwrap();
        assert!(resources.has(b"Font"));
    }

    #[test]
    fn review_9_preserves_existing_xobject_names() {
        let (mut doc, page, image) = signed_doc();
        doc.get_dictionary_mut(page).unwrap().set(
            "Resources",
            dictionary! { "XObject" => dictionary! { "GemaFlat0" => image } },
        );
        assert_eq!(flatten_signatures(&mut doc), 1);
        let resources = doc
            .get_dictionary(page)
            .unwrap()
            .get(b"Resources")
            .unwrap()
            .as_dict()
            .unwrap();
        let objects = resources.get(b"XObject").unwrap().as_dict().unwrap();
        assert_eq!(
            objects.get(b"GemaFlat0").unwrap().as_reference().unwrap(),
            image
        );
        assert_eq!(objects.len(), 2);
    }

    #[test]
    fn review_10_unsigned_blank_and_hidden_widgets_are_preserved() {
        let (mut unsigned, _, _) = pending_doc();
        assert_eq!(flatten_signatures(&mut unsigned), 0);
        for flags in [1, 2, 32] {
            let (mut doc, page, _) = signed_doc();
            let annot = doc
                .get_dictionary(page)
                .unwrap()
                .get(b"Annots")
                .unwrap()
                .as_array()
                .unwrap()[0]
                .as_reference()
                .unwrap();
            doc.get_dictionary_mut(annot).unwrap().set("F", flags);
            assert_eq!(flatten_signatures(&mut doc), 0, "F={flags}");
        }
    }

    #[test]
    fn review_10_keeps_pending_fields_and_selected_appearance() {
        let (mut doc, page, image) = signed_doc();
        let annot = doc
            .get_dictionary(page)
            .unwrap()
            .get(b"Annots")
            .unwrap()
            .as_array()
            .unwrap()[0]
            .as_reference()
            .unwrap();
        let normal = doc
            .get_dictionary(annot)
            .unwrap()
            .get(b"AP")
            .unwrap()
            .as_dict()
            .unwrap()
            .get(b"N")
            .unwrap()
            .clone();
        let other = doc.add_object(Stream::new(dictionary! { "Subtype" => "Form", "BBox" => vec![0.into(),0.into(),1.into(),1.into()] }, vec![]));
        let widget = doc.get_dictionary_mut(annot).unwrap();
        widget.set(
            "AP",
            dictionary! { "N" => dictionary! { "Wrong" => other, "Selected" => normal.clone() } },
        );
        widget.set("AS", "Selected");
        let pending =
            doc.add_object(dictionary! { "FT" => "Tx", "T" => Object::string_literal("pending") });
        let acro = doc
            .catalog()
            .unwrap()
            .get(b"AcroForm")
            .unwrap()
            .as_reference()
            .unwrap();
        doc.get_dictionary_mut(acro)
            .unwrap()
            .set("Fields", vec![annot.into(), pending.into()]);
        assert_eq!(flatten_signatures(&mut doc), 1);
        assert!(doc.catalog().unwrap().has(b"AcroForm"));
        assert_eq!(
            doc.get_dictionary(acro)
                .unwrap()
                .get(b"Fields")
                .unwrap()
                .as_array()
                .unwrap(),
            &vec![Object::Reference(pending)]
        );
        let resources = doc
            .get_dictionary(page)
            .unwrap()
            .get(b"Resources")
            .unwrap()
            .as_dict()
            .unwrap();
        assert_eq!(
            resources
                .get(b"XObject")
                .unwrap()
                .as_dict()
                .unwrap()
                .get(b"GemaFlat0")
                .unwrap(),
            &normal
        );
        assert!(doc.objects.contains_key(&image));
    }

    #[test]
    fn review_9_sign_compress_sign_compress_preserves_both_images() {
        let (mut doc, page, _) = signed_doc();
        let mut input = Vec::new();
        doc.save_to(&mut input).unwrap();
        let first = crate::compress(&input, &crate::CompressOptions::default()).unwrap();
        assert_eq!(first.report.flattened_signatures, 1);
        let mut doc = Document::load_mem(&first.output).unwrap();
        let page = doc.get_pages().values().copied().next().unwrap_or(page);
        let image = doc.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Image", "Width" => 10, "Height" => 10,
                "BitsPerComponent" => 8, "ColorSpace" => "DeviceGray",
            },
            vec![255; 100],
        ));
        let appearance = doc.add_object(Stream::new(dictionary! {
            "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(),0.into(),100.into(),50.into()],
            "Resources" => dictionary! { "XObject" => dictionary! { "Im0" => image } },
        }, b"q /Im0 Do Q".to_vec()));
        let annot = doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "Widget", "FT" => "Sig",
            "V" => dictionary! { "Type" => "Sig", "Contents" => Object::string_literal("second signed fixture") },
            "Rect" => vec![100.into(),500.into(),300.into(),550.into()], "AP" => dictionary! { "N" => appearance },
        });
        doc.get_dictionary_mut(page)
            .unwrap()
            .set("Annots", vec![annot.into()]);
        doc.catalog_mut()
            .unwrap()
            .set("AcroForm", dictionary! { "Fields" => vec![annot.into()] });
        input.clear();
        doc.save_to(&mut input).unwrap();
        let second = crate::compress(&input, &crate::CompressOptions::default()).unwrap();
        assert_eq!(second.report.flattened_signatures, 1);
        let doc = Document::load_mem(&second.output).unwrap();
        let page = doc.get_pages()[&1];
        let resources = doc
            .get_dictionary(page)
            .unwrap()
            .get(b"Resources")
            .unwrap()
            .as_dict()
            .unwrap();
        let objects = resources.get(b"XObject").unwrap().as_dict().unwrap();
        let content = Content::decode(&doc.get_page_content(page).unwrap()).unwrap();
        let mut pixels = Vec::new();
        for op in content.operations.iter().filter(|o| o.operator == "Do") {
            let name = op.operands[0].as_name().unwrap();
            let form = doc
                .get_object(objects.get(name).unwrap().as_reference().unwrap())
                .unwrap()
                .as_stream()
                .unwrap();
            let res = form.dict.get(b"Resources").unwrap();
            let res = doc.dereference(res).unwrap().1.as_dict().unwrap();
            let images = doc
                .dereference(res.get(b"XObject").unwrap())
                .unwrap()
                .1
                .as_dict()
                .unwrap();
            let image = doc
                .get_object(images.get(b"Im0").unwrap().as_reference().unwrap())
                .unwrap()
                .as_stream()
                .unwrap();
            pixels.push(image.get_plain_content().unwrap()[0]);
        }
        assert_eq!(
            pixels,
            vec![0, 255],
            "la imagen de cada firmante debe conservar su sitio"
        );
    }

    #[test]
    fn review_10_inherited_signature_field_keeps_unsigned_sibling() {
        let (mut doc, page, _) = signed_doc();
        let signed = doc
            .get_dictionary(page)
            .unwrap()
            .get(b"Annots")
            .unwrap()
            .as_array()
            .unwrap()[0]
            .as_reference()
            .unwrap();
        let pending = doc.add_object(dictionary! { "Subtype" => "Widget", "FT" => "Sig", "T" => Object::string_literal("Pending"), "Rect" => vec![0.into(),0.into(),100.into(),50.into()] });
        let value = doc
            .get_dictionary(signed)
            .unwrap()
            .get(b"V")
            .unwrap()
            .clone();
        let parent = doc
            .add_object(dictionary! { "FT" => "Sig", "V" => value, "Kids" => vec![signed.into()] });
        doc.get_dictionary_mut(signed).unwrap().remove(b"FT");
        doc.get_dictionary_mut(signed).unwrap().remove(b"V");
        doc.get_dictionary_mut(signed)
            .unwrap()
            .set("Parent", parent);
        let acro = doc
            .catalog()
            .unwrap()
            .get(b"AcroForm")
            .unwrap()
            .as_reference()
            .unwrap();
        doc.get_dictionary_mut(acro)
            .unwrap()
            .set("Fields", vec![parent.into(), pending.into()]);
        assert_eq!(flatten_signatures(&mut doc), 1);
        assert_eq!(
            doc.get_dictionary(acro)
                .unwrap()
                .get(b"Fields")
                .unwrap()
                .as_array()
                .unwrap(),
            &vec![Object::Reference(pending)]
        );
    }

    #[test]
    fn review_10_absent_or_unknown_appearance_state_is_preserved() {
        for state in [None, Some("Missing")] {
            let (mut doc, page, _) = signed_doc();
            let annot = doc
                .get_dictionary(page)
                .unwrap()
                .get(b"Annots")
                .unwrap()
                .as_array()
                .unwrap()[0]
                .as_reference()
                .unwrap();
            let normal = doc
                .get_dictionary(annot)
                .unwrap()
                .get(b"AP")
                .unwrap()
                .as_dict()
                .unwrap()
                .get(b"N")
                .unwrap()
                .clone();
            let widget = doc.get_dictionary_mut(annot).unwrap();
            widget.set(
                "AP",
                dictionary! { "N" => dictionary! { "Selected" => normal } },
            );
            if let Some(state) = state {
                widget.set("AS", state);
            }
            assert_eq!(flatten_signatures(&mut doc), 0);
            assert!(doc.catalog().unwrap().has(b"AcroForm"));
        }
    }

    #[test]
    fn review_10_null_signature_value_with_blank_appearance_is_preserved() {
        let (mut doc, page, _) = pending_doc();
        let annot = doc
            .get_dictionary(page)
            .unwrap()
            .get(b"Annots")
            .unwrap()
            .as_array()
            .unwrap()[0]
            .as_reference()
            .unwrap();
        doc.get_dictionary_mut(annot)
            .unwrap()
            .set("V", Object::Null);
        assert_eq!(flatten_signatures(&mut doc), 0);
    }

    fn pending_doc() -> (Document, ObjectId, ObjectId) {
        let (mut doc, page, image) = doc_with_signature();
        let widget = doc
            .get_dictionary(page)
            .unwrap()
            .get(b"Annots")
            .unwrap()
            .as_array()
            .unwrap()[0]
            .as_reference()
            .unwrap();
        let form = doc
            .get_dictionary(widget)
            .unwrap()
            .get(b"AP")
            .unwrap()
            .as_dict()
            .unwrap()
            .get(b"N")
            .unwrap()
            .as_reference()
            .unwrap();
        let stream = doc.get_object_mut(form).unwrap().as_stream_mut().unwrap();
        stream.dict.set("Resources", dictionary! {});
        stream.set_content(b"% DSBlank\nq n Q".to_vec());
        (doc, page, image)
    }

    #[test]
    fn round_a_unsigned_image_with_need_appearances_is_flattened() {
        let (mut doc, page, image) = doc_with_signature();
        assert_eq!(flatten_signatures(&mut doc), 1);
        assert!(doc
            .get_dictionary(page)
            .unwrap()
            .get(b"Annots")
            .unwrap()
            .as_array()
            .unwrap()
            .is_empty());
        assert!(doc.get_object(image).is_ok());
        assert!(!doc.catalog().unwrap().has(b"AcroForm"));
    }

    #[test]
    fn round_a_unsigned_image_without_acroform_is_flattened() {
        let (mut doc, _, _) = doc_with_signature();
        doc.catalog_mut().unwrap().remove(b"AcroForm");
        assert_eq!(flatten_signatures(&mut doc), 1);
    }

    #[test]
    fn round_a_image_signature_and_pending_signature_share_page() {
        let (mut doc, page, _) = doc_with_signature();
        let signed = doc
            .get_dictionary(page)
            .unwrap()
            .get(b"Annots")
            .unwrap()
            .as_array()
            .unwrap()[0]
            .clone();
        let form = doc.add_object(Stream::new(dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(),0.into(),100.into(),50.into()] }, b"% DSBlank\nq n Q".to_vec()));
        let pending = doc.add_object(dictionary! { "Subtype" => "Widget", "FT" => "Sig", "T" => Object::string_literal("Pending"), "Rect" => vec![100.into(),600.into(),300.into(),650.into()], "AP" => dictionary! { "N" => form } });
        doc.get_dictionary_mut(page)
            .unwrap()
            .set("Annots", vec![signed.clone(), pending.into()]);
        let acro = doc
            .catalog()
            .unwrap()
            .get(b"AcroForm")
            .unwrap()
            .as_reference()
            .unwrap();
        doc.get_dictionary_mut(acro)
            .unwrap()
            .set("Fields", vec![signed, pending.into()]);
        assert_eq!(flatten_signatures(&mut doc), 1);
        assert_eq!(
            doc.get_dictionary(page)
                .unwrap()
                .get(b"Annots")
                .unwrap()
                .as_array()
                .unwrap(),
            &vec![Object::Reference(pending)]
        );
        let form = doc.get_dictionary(acro).unwrap();
        assert_eq!(
            form.get(b"Fields").unwrap().as_array().unwrap(),
            &vec![Object::Reference(pending)]
        );
        assert!(form.get(b"NeedAppearances").unwrap().as_bool().unwrap());
    }

    #[test]
    fn round_a_nested_image_and_resource_cycles_are_bounded() {
        let (mut doc, page, _) = doc_with_signature();
        let widget = doc
            .get_dictionary(page)
            .unwrap()
            .get(b"Annots")
            .unwrap()
            .as_array()
            .unwrap()[0]
            .as_reference()
            .unwrap();
        let inner = doc
            .get_dictionary(widget)
            .unwrap()
            .get(b"AP")
            .unwrap()
            .as_dict()
            .unwrap()
            .get(b"N")
            .unwrap()
            .as_reference()
            .unwrap();
        let outer = doc.add_object(Stream::new(dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(),0.into(),100.into(),50.into()], "Resources" => dictionary! { "XObject" => dictionary! { "Inner" => inner } } }, b"/Inner Do".to_vec()));
        doc.get_dictionary_mut(widget)
            .unwrap()
            .set("AP", dictionary! { "N" => outer });
        assert_eq!(flatten_signatures(&mut doc), 1);
        let (mut doc, page, _) = pending_doc();
        let widget = doc
            .get_dictionary(page)
            .unwrap()
            .get(b"Annots")
            .unwrap()
            .as_array()
            .unwrap()[0]
            .as_reference()
            .unwrap();
        let form = doc
            .get_dictionary(widget)
            .unwrap()
            .get(b"AP")
            .unwrap()
            .as_dict()
            .unwrap()
            .get(b"N")
            .unwrap()
            .as_reference()
            .unwrap();
        doc.get_object_mut(form)
            .unwrap()
            .as_stream_mut()
            .unwrap()
            .dict
            .set(
                "Resources",
                dictionary! { "XObject" => dictionary! { "Self" => form } },
            );
        assert_eq!(flatten_signatures(&mut doc), 0);
    }

    #[test]
    fn round_a_unsigned_nonimage_paint_is_also_flattened() {
        for paint in [
            "0 0 10 10 re S",
            "0 0 10 10 re f",
            "/Shade sh",
            "BT (Visible) Tj ET",
            "BT [(Visible)] TJ ET",
            "BI /W 1 /H 1 /BPC 8 /CS /G ID x EI",
        ] {
            let (mut doc, page, _) = pending_doc();
            let widget = doc
                .get_dictionary(page)
                .unwrap()
                .get(b"Annots")
                .unwrap()
                .as_array()
                .unwrap()[0]
                .as_reference()
                .unwrap();
            let form = doc
                .get_dictionary(widget)
                .unwrap()
                .get(b"AP")
                .unwrap()
                .as_dict()
                .unwrap()
                .get(b"N")
                .unwrap()
                .as_reference()
                .unwrap();
            doc.get_object_mut(form)
                .unwrap()
                .as_stream_mut()
                .unwrap()
                .set_content(paint.as_bytes().to_vec());
            assert_eq!(flatten_signatures(&mut doc), 1, "{paint}");
        }
    }

    #[test]
    fn round_a_undecodable_appearance_is_preserved_by_flattening() {
        let (mut doc, page, _) = pending_doc();
        let widget = doc
            .get_dictionary(page)
            .unwrap()
            .get(b"Annots")
            .unwrap()
            .as_array()
            .unwrap()[0]
            .as_reference()
            .unwrap();
        let form = doc
            .get_dictionary(widget)
            .unwrap()
            .get(b"AP")
            .unwrap()
            .as_dict()
            .unwrap()
            .get(b"N")
            .unwrap()
            .as_reference()
            .unwrap();
        doc.get_object_mut(form)
            .unwrap()
            .as_stream_mut()
            .unwrap()
            .dict
            .set("Filter", "UnknownFilter");
        assert_eq!(flatten_signatures(&mut doc), 1);
    }

    #[test]
    fn round_a_blank_active_state_stays_pending() {
        let (mut doc, page, image) = pending_doc();
        let widget = doc
            .get_dictionary(page)
            .unwrap()
            .get(b"Annots")
            .unwrap()
            .as_array()
            .unwrap()[0]
            .as_reference()
            .unwrap();
        let blank = doc
            .get_dictionary(widget)
            .unwrap()
            .get(b"AP")
            .unwrap()
            .as_dict()
            .unwrap()
            .get(b"N")
            .unwrap()
            .as_reference()
            .unwrap();
        let stream = doc.get_object_mut(blank).unwrap().as_stream_mut().unwrap();
        stream.set_content(
            [
                b"% DSBlank\n".repeat(100),
                b"q n Q BT () Tj [10 () -10] TJ ET".to_vec(),
            ]
            .concat(),
        );
        stream.compress().unwrap();
        assert!(stream.dict.has(b"Filter"));
        let painted = doc.add_object(Stream::new(dictionary! { "Subtype" => "Form", "BBox" => vec![0.into(),0.into(),100.into(),50.into()], "Resources" => dictionary! { "XObject" => dictionary! { "I" => image } } }, b"/I Do".to_vec()));
        doc.get_dictionary_mut(widget).unwrap().set(
            "AP",
            dictionary! { "N" => dictionary! { "Blank" => blank, "Painted" => painted } },
        );
        doc.get_dictionary_mut(widget).unwrap().set("AS", "Blank");
        assert_eq!(flatten_signatures(&mut doc), 0);
        assert!(doc.catalog().unwrap().has(b"AcroForm"));
        doc.get_dictionary_mut(widget).unwrap().set("AS", "Painted");
        assert_eq!(flatten_signatures(&mut doc), 1);
    }

    #[test]
    fn round_a_active_form_cycle_and_depth_limit_flatten_conservatively() {
        for depth in [0, 40] {
            let (mut doc, page, _) = pending_doc();
            let widget = doc
                .get_dictionary(page)
                .unwrap()
                .get(b"Annots")
                .unwrap()
                .as_array()
                .unwrap()[0]
                .as_reference()
                .unwrap();
            let first = doc
                .get_dictionary(widget)
                .unwrap()
                .get(b"AP")
                .unwrap()
                .as_dict()
                .unwrap()
                .get(b"N")
                .unwrap()
                .as_reference()
                .unwrap();
            let mut current = first;
            for _ in 0..depth {
                let next = doc.add_object(Stream::new(
                    dictionary! { "Subtype" => "Form" },
                    b"q n Q".to_vec(),
                ));
                let stream = doc
                    .get_object_mut(current)
                    .unwrap()
                    .as_stream_mut()
                    .unwrap();
                stream.dict.set(
                    "Resources",
                    dictionary! { "XObject" => dictionary! { "Next" => next } },
                );
                stream.set_content(b"/Next Do".to_vec());
                current = next;
            }
            if depth == 0 {
                let stream = doc.get_object_mut(first).unwrap().as_stream_mut().unwrap();
                stream.dict.set(
                    "Resources",
                    dictionary! { "XObject" => dictionary! { "Self" => first } },
                );
                stream.set_content(b"/Self Do".to_vec());
            }
            assert_eq!(flatten_signatures(&mut doc), 1);
        }
    }

    #[test]
    fn round_a_nonnull_signature_value_flattens_even_a_blank_appearance() {
        let (mut doc, page, _) = pending_doc();
        let widget = doc
            .get_dictionary(page)
            .unwrap()
            .get(b"Annots")
            .unwrap()
            .as_array()
            .unwrap()[0]
            .as_reference()
            .unwrap();
        doc.get_dictionary_mut(widget)
            .unwrap()
            .set("V", dictionary! { "Type" => "Sig" });
        assert_eq!(flatten_signatures(&mut doc), 1);
    }

    #[test]
    fn flattens_signature_into_page_content() {
        let (mut doc, page_id, img_id) = doc_with_signature();
        let n = flatten_signatures(&mut doc);
        assert_eq!(n, 1, "debe aplanar 1 firma");

        let content = doc.get_page_content(page_id).unwrap();
        let s = String::from_utf8_lossy(&content);
        assert!(s.contains("Do"), "la página debe pintar la apariencia: {s}");

        let page = doc.get_dictionary(page_id).unwrap();
        let annots_empty = page
            .get(b"Annots")
            .ok()
            .and_then(|o| o.as_array().ok())
            .map(|a| a.is_empty())
            .unwrap_or(true);
        assert!(annots_empty, "el widget debe salir de /Annots");

        assert!(
            doc.catalog().unwrap().get(b"AcroForm").is_err(),
            "/AcroForm debe eliminarse"
        );
        assert!(
            doc.get_object(img_id).is_ok(),
            "la imagen de firma debe seguir existiendo (preservable)"
        );
    }

    #[test]
    fn flatten_wraps_page_content_in_q_q() {
        // El fix del volteo: el contenido existente queda envuelto en q/Q y el
        // dibujo de la firma arranca con un Q que restaura el CTM por defecto,
        // así no hereda un `cm` de nivel superior que la página dejara activo.
        let (mut doc, page_id, _img) = doc_with_signature();
        assert_eq!(flatten_signatures(&mut doc), 1);

        let contents = doc.get_page_contents(page_id);
        assert!(
            contents.len() >= 3,
            "el /Contents debe ser [q, ...existente, Q+draw]: {}",
            contents.len()
        );
        // primer stream = wrapper que guarda el estado por defecto
        let first = doc.get_object(contents[0]).unwrap().as_stream().unwrap();
        assert_eq!(first.content, b"q\n", "el primer stream debe ser `q`");
        // último stream = reset Q antes del Do de la firma
        let last = doc
            .get_object(*contents.last().unwrap())
            .unwrap()
            .as_stream()
            .unwrap();
        let s = String::from_utf8_lossy(&last.content);
        assert!(
            s.trim_start().starts_with('Q'),
            "el draw debe empezar con Q (reset del CTM): {s}"
        );
        assert!(s.contains("Do"), "y contener el Do de la firma: {s}");
    }

    #[test]
    fn no_signatures_is_noop() {
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 10.into(), 10.into()],
        });
        doc.objects.insert(
            pages_id,
            Object::Dictionary(
                dictionary! { "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1 },
            ),
        );
        let cat = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        doc.trailer.set("Root", cat);
        assert_eq!(flatten_signatures(&mut doc), 0);
    }

    #[test]
    fn flatten_matrix_maps_bbox_to_rect() {
        // BBox [0 0 100 50], Matrix identidad, Rect [100 700 300 750]
        // → sx = 200/100 = 2, sy = 50/50 = 1, e = 100, f = 700.
        let a = compute_flatten_matrix(
            &[0.0, 0.0, 100.0, 50.0],
            &Matrix::IDENTITY,
            &[100.0, 700.0, 300.0, 750.0],
        );
        assert!((a.a - 2.0).abs() < 1e-4, "sx: {}", a.a);
        assert!((a.d - 1.0).abs() < 1e-4, "sy: {}", a.d);
        assert!((a.e - 100.0).abs() < 1e-4, "e: {}", a.e);
        assert!((a.f - 700.0).abs() < 1e-4, "f: {}", a.f);
    }

    #[test]
    fn flatten_matrix_accounts_for_form_matrix() {
        // /Matrix con traslación (e=10, f=20). El BBox [0 0 100 50] transformado
        // → esquinas (10,20)..(110,70), bbox transformado [10 20 110 70] (tw=100,
        // th=50). Rect [100 700 300 750] → sx=200/100=2, sy=50/50=1,
        // e=100-2*10=80, f=700-1*20=680. Si el código usara el BBox CRUDO en vez
        // del transformado, e daría 100 (no 80): este test lo detecta.
        let m = Matrix {
            a: 1.0,
            b: 0.0,
            c: 0.0,
            d: 1.0,
            e: 10.0,
            f: 20.0,
        };
        let a = compute_flatten_matrix(&[0.0, 0.0, 100.0, 50.0], &m, &[100.0, 700.0, 300.0, 750.0]);
        assert!((a.a - 2.0).abs() < 1e-4, "sx: {}", a.a);
        assert!((a.d - 1.0).abs() < 1e-4, "sy: {}", a.d);
        assert!((a.e - 80.0).abs() < 1e-4, "e: {}", a.e);
        assert!((a.f - 680.0).abs() < 1e-4, "f: {}", a.f);
    }
}
