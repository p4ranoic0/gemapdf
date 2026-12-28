//! Censura conservadora y atómica por página, sin rasterizar.
use std::collections::BTreeSet;

use lopdf::{content::Content, dictionary, Dictionary, Document, Object, ObjectId, Stream};

use crate::images::{geometry::Affine, parser, Failure};
use crate::inspect::{Inspector, ResidualRisk};
use crate::options::BudgetMeter;
use crate::stream_read::{read_bounded, read_page_content_bounded, StreamReadError};
use crate::text_geometry::{PageText, UnsupportedReason};
use crate::text_removal::{hide_removed_widths, is_referenced, remove_text_glyphs_inner};
use crate::{EditError, EditOptions, LimitKind, RemovalStatus, TextRegion};

mod graphics;
mod inline;
mod outline;
mod rebuild;
mod sanitize;
use graphics::ColorSpace;
use outline::{Outline, Paint, Painted};
use rebuild::{Rebuilder, Rebuilt};

/// Resultado de la censura de las páginas solicitadas.
#[derive(Debug, Clone)]
pub struct RedactResult {
    /// PDF resultante; idéntico al original si ninguna página pudo censurarse.
    pub output: Vec<u8>,
    /// Una entrada por página solicitada, en orden ascendente (base 0).
    pub pages: Vec<PageRedaction>,
}

/// Decisión atómica para todas las regiones de una página.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct PageRedaction {
    /// Página, base 0.
    pub page: u32,
    /// Si la página se censuró o requiere rasterización.
    pub status: PageRedactionStatus,
    /// Códigos estables de los motivos de rechazo, sin duplicados.
    pub reasons: Vec<String>,
}

/// Estado de una página solicitada.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[non_exhaustive]
pub enum PageRedactionStatus {
    /// Glifos eliminados y regiones cubiertas con negro.
    Redacted,
    /// Página intacta: el llamador debe rasterizarla para censurarla.
    NeedsRaster,
}

/// Censura texto únicamente donde se puede demostrar que no hay otra pintura.
///
/// Usa los límites predeterminados. Si se censura al menos una página, elimina
/// Info del trailer, Metadata del catálogo y, de los StructElem asociados o ambiguos,
/// lo que no sea estructura (ActualText, Alt, E, T, atributos de texto), conservando
/// el árbol. El diccionario de cada página censurada, sus recursos y sus Form se
/// reconstruyen sólo con lo que se usa para pintar: claves conocidas, nombres nuevos,
/// etiquetas de contenido marcado estándar (las demás pasan a Span) y sin comentarios. Elimina también los objetos que queden huérfanos.
/// Las propiedades en línea de los BDC quedan sólo con MCID, Type y Subtype; si el
/// texto alternativo está en `/Properties` se exige NeedsRaster. También lo exigen
/// adjuntos/AF, marcadores, valores de formulario/XFA (incluidas las firmas) y
/// datos ilegibles o cíclicos. Si ninguna página se acepta, devuelve los bytes
/// originales sin sanear.
///
/// Un trazo o relleno puede tocar la región si todos sus bordes la rodean, o la
/// cruzan de lado a lado, asoman al menos 4 pt por ambos extremos y nada esconde
/// ese tramo: un fondo de celda o una línea de tabla. Si algo termina, dobla o se curva dentro,
/// NeedsRaster. Un Form XObject sencillo con texto se vuelca en la página y se trata
/// como ella; los demás se aceptan sin texto, sin claves ajenas a su dibujo
/// y con todo su contenido, también lo que recorta su BBox, fuera de la región.
/// Las imágenes, XObject o inline, deben quedar fuera y no tapar esos 4 pt.
///
/// No se abre el interior de imágenes, perfiles ICC ni programas de fuente, y
/// se conservan los nombres de fuente, de glifo y de tipo de estructura.
///
/// Sólo se censura la página. Se conserva, y puede repetir el texto, lo que está en
/// otra parte del documento: otras páginas, anotaciones fuera de la región (también
/// sus comentarios), destinos con nombre, etiquetas de página, capas, acciones y
/// JavaScript del catálogo, y los identificadores, clases e idioma de la estructura.
///
/// Un espacio vecino cuya caja de tinta toca la región se borra con ella si su
/// `/ToUnicode` dice que es un espacio.
///
/// La tinta usa el ancho sin Tc/Tw y ascenso/descenso de la fuente (o una
/// envolvente conservadora), transformados a la orientación real. No se añade
/// margen espacial: un contacto exacto basta para NeedsRaster. La tolerancia
/// de 0,01 pt al verificar avances nunca autoriza tinta dentro de la región.
///
/// Los avances borrados consecutivos se fusionan (también entre Tj/TJ adyacentes).
/// El ancho total hasta el siguiente glifo conservado sigue siendo observable,
/// al igual que las posiciones y métricas de los glifos conservados. Si un cambio
/// de estado impide fusionar avances, se exige NeedsRaster. No se promete ocultar
/// la longitud del texto a partir de la composición de la página.
pub fn redact_text_regions(
    input: &[u8],
    regions: &[TextRegion],
) -> Result<RedactResult, EditError> {
    redact_text_regions_with(input, regions, &EditOptions::default())
}

/// Como [`redact_text_regions`], con límites de trabajo explícitos.
///
/// Cada página es atómica: ante cualquier riesgo o inspección incompleta se
/// conservan sus streams y recursos originales. El saneamiento global se aplica
/// sólo si alguna página se censura; no cambia la pintura de las demás páginas,
/// aunque las fuentes, imágenes y Form que compartan quedan reconstruidos.
pub fn redact_text_regions_with(
    input: &[u8],
    regions: &[TextRegion],
    opts: &EditOptions,
) -> Result<RedactResult, EditError> {
    if input.len() > opts.max_input_bytes {
        return Err(EditError::LimitExceeded(LimitKind::InputBytes));
    }
    if regions.len() > opts.max_regions {
        return Err(EditError::LimitExceeded(LimitKind::Regions));
    }
    if regions.is_empty() {
        return Ok(RedactResult {
            output: input.to_vec(),
            pages: vec![],
        });
    }
    let mut meter = BudgetMeter::new(&opts.budget);
    let mut original = crate::decrypt::load(input)?;
    let mut inlined = Vec::new();
    let mut forms_meter = BudgetMeter::new(&opts.budget);
    if !original.is_encrypted() {
        let requested: BTreeSet<_> = regions.iter().map(|r| r.page).collect();
        for (number, id) in original.get_pages() {
            if requested.contains(&(number - 1)) {
                if let Some(forms) =
                    crate::forms::inline_text_forms(&mut original, id, opts, &mut forms_meter)
                {
                    inlined.push((number - 1, id, forms));
                }
            }
        }
    }
    let with_inlined = if inlined.is_empty() {
        None
    } else {
        let mut bytes = Vec::new();
        original
            .save_to(&mut bytes)
            .map_err(|e| EditError::Io(e.to_string()))?;
        Some(bytes)
    };
    let prepared = if original.is_encrypted() {
        None
    } else {
        inline::prepare(&original, regions, opts)?
    };
    let (source, inline_images) = match (&prepared, &with_inlined) {
        (Some((bytes, images)), _) => (bytes.as_slice(), Some(images)),
        (None, Some(bytes)) => (bytes.as_slice(), None),
        (None, None) => (input, None),
    };
    let removal = remove_text_glyphs_inner(source, regions, opts, &mut meter, true)?;
    let candidate =
        Document::load_mem(&removal.output).map_err(|e| EditError::Parse(e.to_string()))?;
    let page_ids = original.get_pages();
    let candidate_ids = candidate.get_pages();
    let requested: BTreeSet<_> = regions.iter().map(|r| r.page).collect();
    let mut pages = Vec::new();
    let mut updates = Vec::new();
    let mut rebuilt = Rebuilt::default();
    for page in requested {
        let mut reasons = Vec::new();
        if regions.iter().filter(|r| r.page == page).any(|r| {
            [r.x, r.y, r.width, r.height, r.x + r.width, r.y + r.height]
                .iter()
                .any(|v| !(*v as f32).is_finite())
        }) {
            reasons.push("page_geometry".into());
        }
        for report in removal.regions.iter().filter(|r| r.page == page) {
            match report.status {
                RemovalStatus::Removed | RemovalStatus::NothingFound => {}
                RemovalStatus::SkippedPageGeometry => reasons.push("page_geometry".into()),
                _ => reasons.push("text_not_removed".into()),
            }
        }
        // Form y ActualText los decide inspect_page: revisa los primeros por
        // dentro y sólo rechaza el texto alternativo que no se puede retirar.
        for risk in removal.residual_risks.iter().filter(|r| {
            r.page() == page
                && !matches!(
                    r,
                    ResidualRisk::FormXObject { .. } | ResidualRisk::ActualText { .. }
                )
        }) {
            reasons.push(format!("residual_risk:{}", risk.kind()));
        }
        if removal
            .inspection_gaps
            .iter()
            .any(|g| g.page.is_none() || g.page == Some(page))
        {
            reasons.push("inspection_incomplete".into());
        }
        if let Some(&page_id) = page.checked_add(1).and_then(|p| page_ids.get(&p)) {
            if !original.is_encrypted() {
                inspect_page(
                    &original,
                    page_id,
                    page,
                    regions,
                    opts,
                    &mut meter,
                    &mut reasons,
                )?;
            }
            let old = original.get_page_contents(page_id);
            // También bloquea aliases y referencias ajenas a /Contents: nunca
            // declarar censurado si el stream con el secreto quedó en el archivo.
            if removal
                .regions
                .iter()
                .any(|r| r.page == page && r.status == RemovalStatus::Removed)
                && old.iter().any(|id| candidate.objects.contains_key(id))
            {
                reasons.push("residual_risk:shared_content_stream".into());
            }
            // Un Form volcado, o el stream que lo dibujaba, puede seguir en uso en
            // otra página: allí conservaría el texto.
            let still_used = |id| {
                candidate.objects.contains_key(&id)
                    || inlined
                        .iter()
                        .any(|(other, _, f)| *other != page && f.sources().any(|o| o == id))
            };
            if inlined
                .iter()
                .any(|(own, _, forms)| *own == page && forms.sources().any(still_used))
            {
                reasons.push("residual_risk:form_xobject".into());
            }
            if reasons.is_empty() {
                let bytes = read_page_content_bounded(
                    &candidate,
                    candidate_ids[&(page + 1)],
                    opts,
                    &mut meter,
                )
                .map_err(read_error)?;
                let mut content =
                    Content::decode(&bytes).map_err(|e| EditError::Parse(e.to_string()))?;
                strip_alternative_text(&mut content);
                let surviving = crate::text_geometry::interpret_content(
                    &candidate,
                    candidate_ids[&(page + 1)],
                    &content,
                )
                .map_err(|e| EditError::Parse(e.to_string()))?;
                let selected: Vec<_> = regions.iter().filter(|r| r.page == page).collect();
                if unmeasured(&surviving)
                    || surviving.glyphs.iter().any(|g| {
                        g.has_ink
                            && (g.ink_bounds.iter().any(|n| !n.is_finite())
                                || touches(g.ink_bounds, &selected, 0.))
                    })
                {
                    reasons.push("surviving_text_in_region".into());
                } else {
                    let mut hidden = hide_removed_widths(content)
                        .ok_or_else(|| EditError::Parse("invalid text operands".into()))?;
                    let checked = crate::text_geometry::interpret_content(
                        &candidate,
                        candidate_ids[&(page + 1)],
                        &hidden,
                    )
                    .map_err(|e| EditError::Parse(e.to_string()))?;
                    if hidden.operations.iter().any(|op| {
                        op.operator == "TJ"
                            && op
                                .operands
                                .first()
                                .and_then(|o| o.as_array().ok())
                                .and_then(|a| a.last())
                                .and_then(graphics::number)
                                .is_some()
                    }) || unmeasured(&checked)
                        || checked.glyphs.iter().any(|g| {
                            g.has_ink
                                && (g.ink_bounds.iter().any(|n| !n.is_finite())
                                    || touches(g.ink_bounds, &selected, 0.))
                        })
                        || surviving.glyphs.len() != checked.glyphs.len()
                        || surviving
                            .glyphs
                            .iter()
                            .zip(&checked.glyphs)
                            .any(|(old, new)| {
                                old.code != new.code
                                    || (old.origin.0 - new.origin.0).abs() > 0.01
                                    || (old.origin.1 - new.origin.1).abs() > 0.01
                            })
                    {
                        reasons.push("width_rewrite_verification".into());
                    } else if let Some((dict, fresh)) =
                        rebuild_page(&original, page_id, &mut hidden, opts, &mut meter, &rebuilt)
                    {
                        rebuilt.merge(fresh);
                        let images = inline_images.and_then(|all| all.get(&page));
                        let bytes = inline::encode(hidden, images.map_or(&[], Vec::as_slice))?;
                        let mut wrapped = b"q\n".to_vec();
                        wrapped.extend(bytes);
                        // El path no pertenece al estado gráfico; n lo descarta antes de cubrir.
                        wrapped.extend_from_slice(b"\nQ\nn\n");
                        for r in regions.iter().filter(|r| r.page == page) {
                            wrapped.extend_from_slice(
                                format!("q 0 g {} {} {} {} re f Q\n", r.x, r.y, r.width, r.height)
                                    .as_bytes(),
                            );
                        }
                        updates.push((page_id, old, dict, wrapped));
                    } else {
                        reasons.push("resource_data".into());
                    }
                }
            }
        } else {
            reasons.push("text_not_removed".into());
        }
        reasons.sort();
        reasons.dedup();
        pages.push(PageRedaction {
            page,
            status: if reasons.is_empty() {
                PageRedactionStatus::Redacted
            } else {
                PageRedactionStatus::NeedsRaster
            },
            reasons,
        });
    }
    if updates.is_empty() {
        return Ok(RedactResult {
            output: input.to_vec(),
            pages,
        });
    }
    for (_, page_id, forms) in inlined {
        if !updates.iter().any(|(id, ..)| *id == page_id) {
            forms.undo(&mut original, page_id);
        }
    }
    let sanitized_pages: BTreeSet<ObjectId> = updates.iter().map(|(id, ..)| *id).collect();
    match sanitize::document(&mut original, &sanitized_pages, &mut meter) {
        // Sin presupuesto para sanear no se certifica nada, pero el llamador
        // conserva la salida segura: rasterizar.
        Err(EditError::LimitExceeded(_)) => {
            for page in pages.iter_mut().filter(|p| p.reasons.is_empty()) {
                page.status = PageRedactionStatus::NeedsRaster;
                page.reasons.push("inspection_incomplete".into());
            }
            return Ok(RedactResult {
                output: input.to_vec(),
                pages,
            });
        }
        other => other?,
    }
    rebuilt.apply(&mut original);
    for (page_id, old, mut dict, bytes) in updates {
        let stream = original.add_object(Stream::new(dictionary! {}, bytes));
        dict.set("Contents", stream);
        original.objects.insert(page_id, dict.into());
        for id in old {
            if !is_referenced(&original, id) {
                original.objects.remove(&id);
            }
        }
    }
    drop_unused_inherited_resources(&mut original);
    let mut output = Vec::new();
    original.prune_objects();
    original
        .save_to(&mut output)
        .map_err(|e| EditError::Io(e.to_string()))?;
    Ok(RedactResult { output, pages })
}

fn rebuild_page(
    doc: &Document,
    id: ObjectId,
    content: &mut Content,
    opts: &EditOptions,
    meter: &mut BudgetMeter,
    done: &Rebuilt,
) -> Option<(Dictionary, Rebuilt)> {
    // La inspección ya recorrió estos padres sin encontrar ciclos.
    let page = doc.get_dictionary(id).ok()?;
    let mut node = page;
    let resources = loop {
        if let Ok(value) = node.get(b"Resources") {
            break Some(doc.dereference(value).ok()?.1.as_dict().ok()?);
        }
        match node.get(b"Parent") {
            Ok(parent) => node = doc.dereference(parent).ok()?.1.as_dict().ok()?,
            Err(_) => break None,
        }
    };
    let mut rebuilder = Rebuilder {
        doc,
        opts,
        meter,
        done,
        fresh: Rebuilt::default(),
        open: Vec::new(),
    };
    let dict = rebuilder.page(page, resources, content)?;
    Some((dict, rebuilder.fresh))
}

/// Las páginas censuradas ya tienen recursos propios. Si ninguna otra los hereda,
/// los del árbol sobran y podrían guardar una copia.
fn drop_unused_inherited_resources(doc: &mut Document) {
    let pages: BTreeSet<_> = doc.get_pages().into_values().collect();
    let own = |id: &ObjectId| doc.get_dictionary(*id).is_ok_and(|p| p.has(b"Resources"));
    if !pages.iter().all(own) {
        return;
    }
    let mut parents: Vec<ObjectId> = pages.into_iter().collect();
    let mut seen = BTreeSet::new();
    while let Some(id) = parents.pop() {
        let Ok(node) = doc.get_dictionary_mut(id) else {
            continue;
        };
        if node.has_type(b"Pages") {
            node.remove(b"Resources");
        }
        if let Ok(parent) = node.get(b"Parent").and_then(Object::as_reference) {
            if seen.insert(parent) {
                parents.push(parent);
            }
        }
    }
}

fn read_error(error: StreamReadError) -> EditError {
    match error {
        StreamReadError::Budget(kind) => EditError::LimitExceeded(kind),
        _ => EditError::Parse("unreadable redaction content".into()),
    }
}

/// Deja el contenido marcado sin texto alternativo ni otra clave o etiqueta que
/// pueda guardar una copia (`/Contents` de un artefacto, dicts anidados).
fn strip_alternative_text(content: &mut Content) {
    rebuild::neutral_marks(content);
    for op in &mut content.operations {
        if op.operator != "BDC" {
            continue;
        }
        if let Some(Object::Dictionary(properties)) = op.operands.get_mut(1) {
            *properties = plain_properties(properties);
        }
    }
}

/// MCID, y Type y Subtype si son los de un artefacto.
fn plain_properties(properties: &Dictionary) -> Dictionary {
    let mut kept = Dictionary::new();
    if let Ok(value @ Object::Integer(_)) = properties.get(b"MCID") {
        kept.set("MCID", value.clone());
    }
    for key in ["Type", "Subtype"] {
        if let Ok(Object::Name(name)) = properties.get(key.as_bytes()) {
            if matches!(
                &name[..],
                b"Pagination"
                    | b"Layout"
                    | b"Page"
                    | b"Background"
                    | b"Header"
                    | b"Footer"
                    | b"Watermark"
            ) {
                kept.set(key, Object::Name(name.clone()));
            }
        }
    }
    kept
}

/// Texto sin medir en la propia página; los Form se inspeccionan aparte.
fn unmeasured(text: &PageText) -> bool {
    text.unsupported
        .iter()
        .any(|u| !matches!(u.reason, UnsupportedReason::FormXObject { .. }))
}

fn touches(bounds: [f64; 4], regions: &[&TextRegion], margin: f64) -> bool {
    regions.iter().any(|r| r.touches(bounds, margin))
}

fn inspect_page(
    doc: &Document,
    id: ObjectId,
    page: u32,
    regions: &[TextRegion],
    opts: &EditOptions,
    meter: &mut BudgetMeter,
    reasons: &mut Vec<String>,
) -> Result<(), EditError> {
    // get_page_contents omite entradas malformadas y algunos aliases. No
    // aceptar una página vacía si el lector dejó contenido sin enumerar.
    let page_dict = doc
        .get_dictionary(id)
        .map_err(|e| EditError::Parse(e.to_string()))?;
    let is_stream = |value: &Object| matches!(value, Object::Reference(id) if matches!(doc.objects.get(id), Some(Object::Stream(_))));
    let contents_valid = match page_dict.get(b"Contents") {
        Err(_) => true,
        Ok(Object::Array(items)) => items.iter().all(is_stream),
        Ok(value) => is_stream(value),
    };
    if !contents_valid {
        reasons.push("inspection_incomplete".into());
        return Ok(());
    }
    for key in [b"AF".as_slice()] {
        if page_dict.has(key) {
            reasons.push(format!("residual_risk:{}", String::from_utf8_lossy(key)));
        }
    }
    let raw = match read_page_content_bounded(doc, id, opts, meter) {
        Ok(raw) => raw,
        Err(StreamReadError::Budget(kind)) => return Err(EditError::LimitExceeded(kind)),
        Err(_) => {
            reasons.push("inspection_incomplete".into());
            return Ok(());
        }
    };
    let parsed = match parser::parse(&raw, opts, meter) {
        Ok(parsed) => parsed,
        Err(Failure::Budget(kind)) => return Err(EditError::LimitExceeded(kind)),
        Err(Failure::Content) => {
            reasons.push("inspection_incomplete".into());
            return Ok(());
        }
    };
    let selected: Vec<_> = regions.iter().filter(|r| r.page == page).collect();
    let mut inspector = Inspector::new(doc, meter);
    for risk in inspector.redaction_document_risks(page, opts.max_decompressed_bytes) {
        reasons.push(format!("residual_risk:{risk}"));
    }
    inspector.inspect_redaction_page_data(page_dict, page, opts.max_decompressed_bytes);
    inspector.inspect_structure(page);
    let inherited = inspector.resources(id, page);
    // /Resources se hereda como diccionario entero, no recurso por recurso.
    let resources = &inherited[..inherited.len().min(1)];
    // Se inspecciona el original: el borrador puede haber separado streams compartidos.
    inspector.inspect_shared_content(&doc.get_page_contents(id), page, &doc.get_pages());
    let expanded: Vec<_> = selected
        .iter()
        .map(|r| TextRegion {
            x: r.x - 1.,
            y: r.y - 1.,
            width: r.width + 2.,
            height: r.height + 2.,
            ..(*r).clone()
        })
        .collect();
    inspector.inspect_annotations(
        doc.get_dictionary(id)
            .map_err(|e| EditError::Parse(e.to_string()))?,
        page,
        &expanded.iter().collect::<Vec<_>>(),
    );
    for invocation in &parsed.invocations {
        let Some(name) = &invocation.name else {
            continue; // set_aside las comprueba juntas
        };
        match inspector.resource(resources, b"XObject", name, page) {
            Some(Object::Stream(stream)) => {
                match stream.dict.get(b"Subtype").and_then(Object::as_name) {
                    // inspect_paths lo revisa con el estado gráfico del momento.
                    Ok(b"Form") => {}
                    Ok(b"Image") => {
                        let b = invocation.ctm.bounds();
                        if touches([b.x, b.y, b.x + b.width, b.y + b.height], &selected, 1.) {
                            reasons.push("image_in_region".into());
                        }
                    }
                    _ => reasons.push("inspection_incomplete".into()),
                }
            }
            _ => reasons.push("inspection_incomplete".into()),
        }
    }
    let readable = if parsed.invocations.iter().all(|i| i.name.is_some()) {
        Some(raw)
    } else {
        inline::set_aside(&raw, &parsed, &selected).map(|(content, _)| content)
    };
    if let Some(readable) = readable {
        match Content::decode(&readable) {
            Ok(mut content) => {
                // Lo que quede tras retirar el texto en línea está en /Properties,
                // que otras páginas pueden compartir: eso sí se rechaza.
                strip_alternative_text(&mut content);
                inspector.inspect_marked_content(&content, resources, page);
                // Todas, también las que no se usan: el diccionario puede seguir en
                // el archivo por otra página.
                if let Some(all) = resources.first().and_then(|r| r.get(b"Properties").ok()) {
                    let plain = inspector.deref_dict(all, Some(page)).is_some_and(|all| {
                        all.iter().all(|(_, value)| {
                            inspector
                                .deref_dict(value, Some(page))
                                .is_some_and(|properties| {
                                    properties.iter().all(|(_, v)| {
                                        matches!(v, Object::Integer(_) | Object::Name(_))
                                    }) || matches!(
                                        properties.get(b"Type").and_then(Object::as_name),
                                        Ok(b"OCG" | b"OCMD")
                                    )
                                })
                        })
                    });
                    if !plain {
                        reasons.push("residual_risk:actual_text".into());
                    }
                }
                let geometry_known = crate::text_geometry::interpret_content(doc, id, &content)
                    .is_ok_and(|text| {
                        text.glyphs.iter().all(|g| {
                            [
                                g.origin.0,
                                g.origin.1,
                                g.advance,
                                g.font_size_eff,
                                g.baseline_dir.0,
                                g.baseline_dir.1,
                                g.ascent_dir.0,
                                g.ascent_dir.1,
                            ]
                            .iter()
                            .all(|n| n.is_finite())
                        })
                    });
                if !geometry_known {
                    reasons.push("inspection_incomplete".into());
                }
                for op in &content.operations {
                    if (op.operator == "Tf"
                        && op
                            .operands
                            .get(1)
                            .and_then(graphics::number)
                            .is_some_and(|n| n <= 0.))
                        || (op.operator == "Tz"
                            && op
                                .operands
                                .first()
                                .and_then(graphics::number)
                                .is_some_and(|n| n <= 0.))
                    {
                        reasons.push("unsupported_text_scale".into());
                    }
                    if op.operator == "Tf" {
                        if let Some(name) = op.operands.first().and_then(|v| v.as_name().ok()) {
                            if let Some(Object::Dictionary(font)) =
                                inspector.resource(resources, b"Font", name, page)
                            {
                                if matches!(
                                    font.get(b"Subtype").and_then(Object::as_name),
                                    Ok(b"Type3")
                                ) {
                                    reasons.push("type3_font".into());
                                }
                            }
                        }
                    }
                }
                let scope = Scope {
                    regions: &selected,
                    page,
                    opts,
                    depth: 0,
                };
                let checked =
                    Graphics::initial(&mut inspector, resources, page).and_then(|state| {
                        inspect_paths(
                            &content,
                            scope,
                            reasons,
                            &mut inspector,
                            resources,
                            state,
                            &mut Painted::default(),
                        )
                    });
                if checked.is_none() {
                    reasons.push("inspection_incomplete".into());
                }
            }
            Err(_) => reasons.push("inspection_incomplete".into()),
        }
    } else {
        reasons.push("inline_image".into());
    }
    for risk in inspector.risks {
        reasons.push(match risk {
            ResidualRisk::Annotation { .. } => "annotation_in_region".into(),
            _ => format!("residual_risk:{}", risk.kind()),
        });
    }
    if !inspector.gaps.is_empty() {
        reasons.push("inspection_incomplete".into());
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct Graphics {
    ctm: Affine,
    width: f64,
    miter: f64,
    cap: i64,
    join: i64,
    fill: ColorSpace,
    stroke: ColorSpace,
    text_mode: i64,
    dashed: bool,
    /// Recorte vigente si es un rectángulo; `None` si tiene cualquier otra forma.
    clip: Option<[f64; 4]>,
}

impl Graphics {
    fn initial<'a>(
        inspector: &mut Inspector<'a>,
        resources: &[&'a Dictionary],
        page: u32,
    ) -> Option<Self> {
        Some(Self {
            ctm: Affine::IDENTITY,
            width: 1.,
            miter: 10.,
            cap: 0,
            join: 0,
            fill: graphics::named_color(inspector, resources, page, b"DeviceGray", 0)?,
            stroke: graphics::named_color(inspector, resources, page, b"DeviceGray", 0)?,
            text_mode: 0,
            dashed: false,
            clip: Some(outline::UNBOUNDED),
        })
    }
}

#[derive(Clone, Copy)]
struct Scope<'r> {
    regions: &'r [&'r TextRegion],
    page: u32,
    opts: &'r EditOptions,
    /// 0 en la página; suma uno por cada Form anidado.
    depth: usize,
}

const MAX_FORM_DEPTH: usize = 4;

/// Acepta un Form sólo si no tiene texto ni nada que toque la región. No se
/// apoya en que `/BBox` recorte: lo recortado sigue dentro del archivo.
fn inspect_form<'a>(
    stream: &'a Stream,
    scope: Scope<'_>,
    inspector: &mut Inspector<'a>,
    mut state: Graphics,
    painted: &mut Painted,
) -> Option<()> {
    let page = scope.page;
    if scope.depth >= MAX_FORM_DEPTH {
        return None;
    }
    // Lo demás puede cambiar qué se ve (OC, Ref, OPI). Lo aceptado se reconstruye.
    let known: [&[u8]; 13] = [
        b"Type",
        b"Subtype",
        b"FormType",
        b"Name",
        b"BBox",
        b"Matrix",
        b"Resources",
        b"Group",
        b"Length",
        b"Filter",
        b"DecodeParms",
        b"StructParent",
        b"StructParents",
    ];
    if stream.dict.iter().any(|(k, _)| !known.contains(&&k[..])) {
        return None;
    }
    let mut numbers = |key: &[u8]| -> Option<Vec<f64>> {
        let items = inspector.deref(stream.dict.get(key).ok()?, Some(page))?;
        let items = items.as_array().ok()?;
        items
            .iter()
            .map(|v| graphics::number(inspector.deref(v, Some(page))?))
            .collect()
    };
    let bbox: [f64; 4] = numbers(b"BBox")?.try_into().ok()?;
    if stream.dict.has(b"Matrix") {
        state.ctm = Affine(numbers(b"Matrix")?.try_into().ok()?).mul(state.ctm);
        if state.ctm.0.iter().any(|v| !v.is_finite()) {
            return None;
        }
    }
    let mut boundary = Outline::default();
    boundary.rect(
        [bbox[0], bbox[1], bbox[2] - bbox[0], bbox[3] - bbox[1]],
        state.ctm,
    );
    state.clip = boundary.clip(state.clip, scope.regions);
    let resources = [inspector.deref_dict(stream.dict.get(b"Resources").ok()?, Some(page))?];
    let cap = scope
        .opts
        .max_decompressed_bytes
        .min(inspector.meter().remaining_bytes());
    let doc = inspector.doc();
    let raw = read_bounded(doc, stream, cap, inspector.meter()).ok()?;
    inspector.meter().charge_bytes(raw.len()).ok()?;
    // El tokenizador estricto rechaza lo que lopdf descartaría en silencio.
    let parsed = parser::parse(&raw, scope.opts, inspector.meter()).ok()?;
    if parsed.invocations.iter().any(|i| i.name.is_none()) {
        return None;
    }
    let content = Content::decode(&raw).ok()?;
    if content
        .operations
        .iter()
        .any(|op| matches!(op.operator.as_str(), "Tj" | "TJ" | "'" | "\"" | "BDC"))
    {
        return None;
    }
    let mut reasons = Vec::new();
    let scope = Scope {
        depth: scope.depth + 1,
        ..scope
    };
    inspect_paths(
        &content,
        scope,
        &mut reasons,
        inspector,
        &resources,
        state,
        painted,
    )?;
    reasons.is_empty().then_some(())
}

// Caja conservadora de los puntos de control, transformados al construir el path.
// Incluye el ancho de trazo y las uniones; ignorar el clip sólo produce rechazos.
fn inspect_paths<'a>(
    content: &Content,
    scope: Scope<'_>,
    reasons: &mut Vec<String>,
    inspector: &mut Inspector<'a>,
    resources: &[&'a Dictionary],
    mut state: Graphics,
    painted: &mut Painted,
) -> Option<()> {
    let Scope { regions, page, .. } = scope;
    let mut stack = Vec::new();
    let mut outline = Outline::default();
    let mut clipping = false;
    let mut bounds: Option<[f64; 4]> = None;
    let mut in_text = false;
    let mut marked = 0usize;
    let mut compatibility = 0usize;
    for op in &content.operations {
        let v = &op.operands;
        let numbers = |n: usize| -> Option<Vec<f64>> {
            if v.len() != n {
                return None;
            }
            v.iter().map(graphics::number).collect()
        };
        if matches!(op.operator.as_str(), "Tj" | "TJ" | "'" | "\"")
            && (!state.fill.text_safe()
                || (matches!(state.text_mode, 1 | 2 | 5 | 6) && !state.stroke.text_safe()))
        {
            reasons.push("text_color_space".into());
        }
        if matches!(op.operator.as_str(), "Tj" | "TJ" | "'" | "\"")
            && matches!(state.text_mode, 1 | 2 | 5 | 6)
        {
            reasons.push("stroked_text".into());
        }
        if matches!(op.operator.as_str(), "Tj" | "TJ" | "'" | "\"") && state.text_mode >= 4 {
            state.clip = None;
        }
        match op.operator.as_str() {
            "q" if v.is_empty() && !in_text => stack.push(state),
            "Q" if v.is_empty() && !in_text => state = stack.pop()?,
            "cm" => {
                let n = numbers(6)?;
                state.ctm = Affine(n.try_into().ok()?).mul(state.ctm);
                if state.ctm.0.iter().any(|v| !v.is_finite()) {
                    return None;
                }
            }
            "w" => {
                state.width = *numbers(1)?.first()?;
                if state.width < 0. {
                    return None;
                }
            }
            "M" => {
                state.miter = *numbers(1)?.first()?;
                if state.miter < 1. {
                    return None;
                }
            }
            "m" | "l" | "c" | "v" | "y" | "re" => {
                let n = numbers(match op.operator.as_str() {
                    "c" => 6,
                    "re" | "v" | "y" => 4,
                    _ => 2,
                })?;
                match op.operator.as_str() {
                    "m" => outline.start(state.ctm.point([n[0], n[1]])),
                    "l" => outline.line(state.ctm.point([n[0], n[1]])),
                    "re" => outline.rect([n[0], n[1], n[2], n[3]], state.ctm),
                    _ => {
                        let points: Vec<_> = n
                            .chunks_exact(2)
                            .map(|p| state.ctm.point([p[0], p[1]]))
                            .collect();
                        outline.curve(&points)
                    }
                }
                let points = if op.operator == "re" {
                    vec![
                        [n[0], n[1]],
                        [n[0] + n[2], n[1]],
                        [n[0], n[1] + n[3]],
                        [n[0] + n[2], n[1] + n[3]],
                    ]
                } else {
                    n.chunks_exact(2).map(|p| [p[0], p[1]]).collect()
                };
                for p in points {
                    let [x, y] = state.ctm.point(p);
                    if !x.is_finite() || !y.is_finite() {
                        return None;
                    }
                    bounds = Some(match bounds {
                        Some(b) => [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)],
                        None => [x, y, x, y],
                    });
                }
            }
            "S" | "s" | "f" | "F" | "f*" | "B" | "B*" | "b" | "b*" => {
                if !v.is_empty() {
                    return None;
                }
                let stroke = !matches!(op.operator.as_str(), "f" | "F" | "f*");
                let mut b = bounds;
                let mut reach = [0.; 2];
                let mut half = None;
                if stroke {
                    let join = if state.join == 0 { state.miter } else { 1. };
                    let cap = if state.cap == 2 {
                        std::f64::consts::SQRT_2
                    } else {
                        1.
                    };
                    let width = if state.width == 0. { 1. } else { state.width };
                    let radius = width / 2. * join.max(cap);
                    let [a, by, c, d, _, _] = state.ctm.0;
                    let dx = radius * a.hypot(c);
                    let dy = radius * by.hypot(d);
                    if !dx.is_finite() || !dy.is_finite() {
                        return None;
                    }
                    reach = [dx, dy];
                    half = Some([width / 2. * a.hypot(c), width / 2. * by.hypot(d)]);
                    if let Some(bounds) = &mut b {
                        bounds[0] -= dx;
                        bounds[2] += dx;
                        bounds[1] -= dy;
                        bounds[3] += dy;
                    }
                }
                if matches!(op.operator.as_str(), "s" | "b" | "b*") {
                    outline.close();
                }
                let fill = !matches!(op.operator.as_str(), "S" | "s");
                let smooth = |used: bool, color| !used || !matches!(color, ColorSpace::Pattern(_));
                let paint = Paint {
                    clip: state.clip,
                    fill,
                    reach,
                    half,
                    plain: smooth(fill, state.fill)
                        && smooth(stroke, state.stroke)
                        && !(stroke && state.dashed),
                };
                let touching = b.is_some_and(|b| touches(b, regions, 1.));
                if !painted.accept(&outline, regions, &paint, touching) {
                    reasons.push("path_in_region".into());
                }
                if std::mem::take(&mut clipping) {
                    state.clip = outline.clip(state.clip, regions);
                }
                outline = Outline::default();
                bounds = None;
            }
            "n" if v.is_empty() => {
                if std::mem::take(&mut clipping) {
                    state.clip = outline.clip(state.clip, regions);
                }
                outline = Outline::default();
                bounds = None;
            }
            "sh" => reasons.push("shading".into()),
            "BT" if v.is_empty() && !in_text => in_text = true,
            "ET" if v.is_empty() && in_text => in_text = false,
            "Tf" => {
                if v.len() != 2 {
                    return None;
                }
                v[0].as_name().ok()?;
                let size = f64::from(v[1].as_float().ok()?);
                if !size.is_finite() {
                    return None;
                }
            }
            "Tc" | "Tw" | "Tz" | "TL" | "Ts" => {
                numbers(1)?;
            }
            "Tr" => {
                if v.len() != 1 || !(0..=7).contains(&v[0].as_i64().ok()?) {
                    return None;
                }
                state.text_mode = v[0].as_i64().ok()?;
            }
            "Tm" => {
                numbers(6)?;
                if !in_text {
                    return None;
                }
            }
            "Td" | "TD" => {
                numbers(2)?;
                if !in_text {
                    return None;
                }
            }
            "T*" => {
                if !v.is_empty() || !in_text {
                    return None;
                }
            }
            "Tj" | "'" => {
                if v.len() != 1 || !in_text {
                    return None;
                }
                v[0].as_str().ok()?;
            }
            "TJ" => {
                if v.len() != 1 || !in_text {
                    return None;
                }
                for item in v[0].as_array().ok()? {
                    if !matches!(item, Object::String(..)) && !item.as_float().ok()?.is_finite() {
                        return None;
                    }
                }
            }
            "\"" => {
                if v.len() != 3 || !in_text {
                    return None;
                }
                if !v[0].as_float().ok()?.is_finite() || !v[1].as_float().ok()?.is_finite() {
                    return None;
                }
                v[2].as_str().ok()?;
            }
            "gs" => {
                if v.len() != 1 {
                    return None;
                }
                graphics::extgstate(inspector, resources, page, v[0].as_name().ok()?, &mut state)?;
            }
            "CS" | "cs" => {
                if v.len() != 1 {
                    return None;
                }
                let color =
                    graphics::named_color(inspector, resources, page, v[0].as_name().ok()?, 0)?;
                if op.operator == "cs" {
                    state.fill = color;
                } else {
                    state.stroke = color;
                }
            }
            "G" | "g" | "RG" | "rg" | "K" | "k" => {
                let (n, name): (usize, &[u8]) = match op.operator.as_str() {
                    "G" | "g" => (1, b"DeviceGray"),
                    "RG" | "rg" => (3, b"DeviceRGB"),
                    _ => (4, b"DeviceCMYK"),
                };
                numbers(n)?;
                let color = graphics::named_color(inspector, resources, page, name, 0)?;
                if matches!(op.operator.as_str(), "g" | "rg" | "k") {
                    state.fill = color;
                } else {
                    state.stroke = color;
                }
            }
            "i" => {
                if !(0. ..=100.).contains(&numbers(1)?[0]) {
                    return None;
                }
            }
            "SC" | "sc" | "SCN" | "scn" => {
                let color = if matches!(op.operator.as_str(), "sc" | "scn") {
                    state.fill
                } else {
                    state.stroke
                };
                graphics::color_values(
                    inspector,
                    resources,
                    page,
                    color,
                    v,
                    matches!(op.operator.as_str(), "scn" | "SCN"),
                )?;
            }
            "J" | "j" => {
                if v.len() != 1 || !(0..=2).contains(&v[0].as_i64().ok()?) {
                    return None;
                }
                if op.operator == "J" {
                    state.cap = v[0].as_i64().ok()?;
                } else {
                    state.join = v[0].as_i64().ok()?;
                }
            }
            "d" => {
                if v.len() != 2 {
                    return None;
                }
                // Los guiones conservan la caja de todo el path, incluyendo
                // la expansión de los caps en cada extremo de un dash.
                let pattern = v[0].as_array().ok()?;
                let mut positive = pattern.is_empty();
                for dash in pattern {
                    let value = dash.as_float().ok()?;
                    if !value.is_finite() || value < 0. {
                        return None;
                    }
                    positive |= value > 0.;
                }
                state.dashed = !pattern.is_empty();
                if !positive || !v[1].as_float().ok()?.is_finite() || v[1].as_float().ok()? < 0. {
                    return None;
                }
            }
            "ri" => {
                if v.len() != 1 {
                    return None;
                }
                graphics::intent(&v[0])?;
            }
            "MP" => {
                if v.len() != 1 {
                    return None;
                }
                v[0].as_name().ok()?;
                let b = state.ctm.bounds();
                if inline::is_mark(op)
                    && !painted.image([b.x, b.y, b.x + b.width, b.y + b.height], regions)
                {
                    reasons.push("path_in_region".into());
                }
            }
            "h" | "W" | "W*" => {
                if !v.is_empty() {
                    return None;
                }
                if op.operator == "h" {
                    outline.close();
                } else {
                    clipping = true;
                }
            }
            "Do" => {
                if in_text || v.len() != 1 {
                    return None;
                }
                let Object::Stream(stream) =
                    inspector.resource(resources, b"XObject", v[0].as_name().ok()?, page)?
                else {
                    return None;
                };
                match stream.dict.get(b"Subtype").and_then(Object::as_name) {
                    Ok(b"Form") => {
                        if inspect_form(stream, scope, inspector, state, painted).is_none() {
                            reasons.push("form_xobject".into());
                            reasons.push("residual_risk:form_xobject".into());
                        }
                    }
                    Ok(b"Image") => {
                        let b = state.ctm.bounds();
                        let b = [b.x, b.y, b.x + b.width, b.y + b.height];
                        if touches(b, regions, 1.) {
                            reasons.push("image_in_region".into());
                        } else if !painted.image(b, regions) {
                            reasons.push("path_in_region".into());
                        }
                    }
                    _ => return None,
                }
            }
            "BMC" | "BDC" => {
                if v.len() != if op.operator == "BMC" { 1 } else { 2 } {
                    return None;
                }
                v[0].as_name().ok()?;
                marked += 1;
            }
            "EMC" => {
                if !v.is_empty() {
                    return None;
                }
                marked = marked.checked_sub(1)?;
            }
            "BX" => {
                if !v.is_empty() {
                    return None;
                }
                compatibility += 1;
            }
            "EX" => {
                if !v.is_empty() {
                    return None;
                }
                compatibility = compatibility.checked_sub(1)?;
            }
            _ => return None,
        }
    }
    (stack.is_empty() && !in_text && marked == 0 && compatibility == 0).then_some(())
}
