//! Censura conservadora y atómica por página, sin rasterizar.
use std::collections::BTreeSet;

use lopdf::{content::Content, dictionary, Document, Object, ObjectId, Stream};

use crate::images::{geometry::Affine, parser, Failure};
use crate::inspect::{Inspector, ResidualRisk};
use crate::options::BudgetMeter;
use crate::stream_read::{read_page_content_bounded, StreamReadError};
use crate::text_removal::{is_referenced, remove_text_glyphs_inner};
use crate::{EditError, EditOptions, LimitKind, RemovalStatus, TextRegion};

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
/// Usa los límites predeterminados. No inspecciona metadata ni XMP.
pub fn redact_text_regions(
    input: &[u8],
    regions: &[TextRegion],
) -> Result<RedactResult, EditError> {
    redact_text_regions_with(input, regions, &EditOptions::default())
}

/// Como [`redact_text_regions`], con límites de trabajo explícitos.
///
/// Cada página es atómica: ante cualquier riesgo o inspección incompleta se
/// conservan sus streams y recursos originales. Páginas sin regiones no cambian.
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
                if inspect_paths(&content, &selected, reasons).is_none() {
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
}

// Caja conservadora de los puntos de control, transformados al construir el path.
// Incluye el ancho de trazo y las uniones; ignorar el clip sólo produce rechazos.
fn inspect_paths(
    content: &Content,
    regions: &[&TextRegion],
    reasons: &mut Vec<String>,
) -> Option<()> {
    let mut state = Graphics {
        ctm: Affine::IDENTITY,
        width: 1.,
        miter: 10.,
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
            v.iter()
                .map(|x| {
                    let n = f64::from(x.as_float().ok()?);
                    n.is_finite().then_some(n)
                })
                .collect()
        };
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
                let scale = state.ctm.0[..4].iter().map(|v| v * v).sum::<f64>().sqrt();
                let margin = 1.
                    + if stroke {
                        state.width.max(1.) * state.miter.max(2.) * scale
                    } else {
                        0.
                    };
                if !margin.is_finite() {
                    return None;
                }
                if bounds.is_some_and(|b| touches(b, regions, margin)) {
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
            // gs puede cambiar fuente, métricas, máscara o transparencia; los
            // patrones pueden esconder pintura no inspeccionada. Rechazo seguro.
            "gs" | "SCN" | "scn" => return None,
            "CS" | "cs" => {
                if v.len() != 1
                    || !matches!(
                        v[0].as_name().ok()?,
                        b"DeviceGray" | b"DeviceRGB" | b"DeviceCMYK"
                    )
                {
                    return None;
                }
            }
            "G" | "g" | "i" => {
                numbers(1)?;
            }
            "RG" | "rg" => {
                numbers(3)?;
            }
            "K" | "k" => {
                numbers(4)?;
            }
            "SC" | "sc" => {
                numbers(v.len())?;
            }
            "J" | "j" => {
                if v.len() != 1 || !(0..=2).contains(&v[0].as_i64().ok()?) {
                    return None;
                }
            }
            "d" => {
                if v.len() != 2 {
                    return None;
                }
                for dash in v[0].as_array().ok()? {
                    if !dash.as_float().ok()?.is_finite() || dash.as_float().ok()? < 0. {
                        return None;
                    }
                }
                if !v[1].as_float().ok()?.is_finite() {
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
