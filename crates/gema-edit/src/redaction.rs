//! Censura conservadora y atómica por página, sin rasterizar.
use std::collections::BTreeSet;

use lopdf::{content::Content, dictionary, Dictionary, Document, Object, ObjectId, Stream};

use crate::images::{geometry::Affine, parser, Failure};
use crate::inspect::{Inspector, ResidualRisk};
use crate::options::BudgetMeter;
use crate::stream_read::{read_page_content_bounded, StreamReadError};
use crate::text_removal::{hide_removed_widths, is_referenced, remove_text_glyphs_inner};
use crate::{EditError, EditOptions, LimitKind, RemovalStatus, TextRegion};

mod graphics;
mod sanitize;
use graphics::ColorSpace;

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
/// Info del trailer, Metadata del catálogo, Metadata/PieceInfo/Thumb de las páginas
/// censuradas y ActualText/Alt/E/T de los StructElem asociados o ambiguos,
/// conservando el árbol. Elimina también los objetos que queden huérfanos.
/// BDC con texto alternativo, adjuntos/AF, marcadores, valores de formulario/XFA
/// y datos ilegibles o cíclicos exigen NeedsRaster. Si ninguna página se acepta,
/// devuelve los bytes originales sin sanear.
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
/// sólo si alguna página se censura; no cambia la pintura de las demás páginas.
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
    let removal = remove_text_glyphs_inner(input, regions, opts, &mut meter)?;
    let mut original = Document::load_mem(input).map_err(|e| EditError::Parse(e.to_string()))?;
    let candidate =
        Document::load_mem(&removal.output).map_err(|e| EditError::Parse(e.to_string()))?;
    let page_ids = original.get_pages();
    let candidate_ids = candidate.get_pages();
    let requested: BTreeSet<_> = regions.iter().map(|r| r.page).collect();
    let mut pages = Vec::new();
    let mut updates = Vec::new();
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
        for risk in removal.residual_risks.iter().filter(|r| r.page() == page) {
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
            if reasons.is_empty() {
                let bytes = read_page_content_bounded(
                    &candidate,
                    candidate_ids[&(page + 1)],
                    opts,
                    &mut meter,
                )
                .map_err(read_error)?;
                let content =
                    Content::decode(&bytes).map_err(|e| EditError::Parse(e.to_string()))?;
                let surviving = crate::text_geometry::interpret_content(
                    &candidate,
                    candidate_ids[&(page + 1)],
                    &content,
                )
                .map_err(|e| EditError::Parse(e.to_string()))?;
                let selected: Vec<_> = regions.iter().filter(|r| r.page == page).collect();
                if !surviving.unsupported.is_empty()
                    || surviving.glyphs.iter().any(|g| {
                        g.has_ink
                            && (g.ink_bounds.iter().any(|n| !n.is_finite())
                                || touches(g.ink_bounds, &selected, 0.))
                    })
                {
                    reasons.push("surviving_text_in_region".into());
                } else {
                    let hidden = hide_removed_widths(content)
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
                    }) || checked.unsupported != surviving.unsupported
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
                    } else {
                        let bytes = hidden
                            .encode()
                            .map_err(|e| EditError::Parse(e.to_string()))?;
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
                        updates.push((page_id, old, wrapped));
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
    let sanitized_pages = updates.iter().map(|(id, _, _)| *id).collect();
    sanitize::document(&mut original, &sanitized_pages, &mut meter)?;
    for (page_id, old, bytes) in updates {
        let stream = original.add_object(Stream::new(dictionary! {}, bytes));
        original
            .get_dictionary_mut(page_id)
            .map_err(|e| EditError::Parse(e.to_string()))?
            .set("Contents", stream);
        for id in old {
            if !is_referenced(&original, id) {
                original.objects.remove(&id);
            }
        }
    }
    let mut output = Vec::new();
    original.prune_objects();
    original
        .save_to(&mut output)
        .map_err(|e| EditError::Io(e.to_string()))?;
    Ok(RedactResult { output, pages })
}

fn read_error(error: StreamReadError) -> EditError {
    match error {
        StreamReadError::Budget(kind) => EditError::LimitExceeded(kind),
        _ => EditError::Parse("unreadable redaction content".into()),
    }
}

fn touches(bounds: [f64; 4], regions: &[&TextRegion], margin: f64) -> bool {
    regions.iter().any(|r| {
        bounds[0] <= r.x + r.width + margin
            && bounds[2] >= r.x - margin
            && bounds[1] <= r.y + r.height + margin
            && bounds[3] >= r.y - margin
    })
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
            reasons.push("inline_image".into());
            continue;
        };
        match inspector.resource(resources, b"XObject", name, page) {
            Some(Object::Stream(stream)) => {
                match stream.dict.get(b"Subtype").and_then(Object::as_name) {
                    Ok(b"Form") => reasons.push("form_xobject".into()),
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
    // Inline no se reescribe: incluso fuera de la región el borrador la rechaza.
    if parsed.invocations.iter().all(|i| i.name.is_some()) {
        match Content::decode(&raw) {
            Ok(content) => {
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
                if inspect_paths(
                    &content,
                    &selected,
                    reasons,
                    &mut inspector,
                    resources,
                    page,
                )
                .is_none()
                {
                    reasons.push("inspection_incomplete".into());
                }
            }
            Err(_) => reasons.push("inspection_incomplete".into()),
        }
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
}

// Caja conservadora de los puntos de control, transformados al construir el path.
// Incluye el ancho de trazo y las uniones; ignorar el clip sólo produce rechazos.
fn inspect_paths<'a>(
    content: &Content,
    regions: &[&TextRegion],
    reasons: &mut Vec<String>,
    inspector: &mut Inspector<'a>,
    resources: &[&'a Dictionary],
    page: u32,
) -> Option<()> {
    let mut state = Graphics {
        ctm: Affine::IDENTITY,
        width: 1.,
        miter: 10.,
        cap: 0,
        join: 0,
        fill: graphics::named_color(inspector, resources, page, b"DeviceGray", 0)?,
        stroke: graphics::named_color(inspector, resources, page, b"DeviceGray", 0)?,
        text_mode: 0,
    };
    let mut stack = Vec::new();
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
                    if let Some(bounds) = &mut b {
                        bounds[0] -= dx;
                        bounds[2] += dx;
                        bounds[1] -= dy;
                        bounds[3] += dy;
                    }
                }
                if b.is_some_and(|b| touches(b, regions, 1.)) {
                    reasons.push("path_in_region".into());
                }
                bounds = None;
            }
            "n" if v.is_empty() => bounds = None,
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
                if !positive || !v[1].as_float().ok()?.is_finite() || v[1].as_float().ok()? < 0. {
                    return None;
                }
            }
            "ri" | "MP" => {
                if v.len() != 1 {
                    return None;
                }
                v[0].as_name().ok()?;
            }
            "h" | "W" | "W*" => {
                if !v.is_empty() {
                    return None;
                }
            }
            "Do" => {
                if in_text {
                    return None;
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
