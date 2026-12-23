//! Selección de glifos, inventario de códigos reutilizables y criterios de rechazo.

use super::*;

#[derive(Debug)]
pub(super) struct Selected {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) font_key: FontKey,
    pub(super) glyphs: Vec<Glyph>,
    pub(super) original_text: Option<String>,
}

pub(super) fn select_sequence(
    page: &PageInfo,
    region: &TextRegion,
) -> Result<Option<Selected>, ReplacementStatus> {
    let hits: Vec<usize> = page
        .text
        .glyphs
        .iter()
        .enumerate()
        .filter(|(_, glyph)| probe_point(glyph, region))
        .map(|(index, _)| index)
        .collect();
    let (Some(&hit_start), Some(&hit_end)) = (hits.first(), hits.last()) else {
        return Ok(None);
    };
    if hits.windows(2).any(|pair| pair[1] != pair[0] + 1) {
        return Err(ReplacementStatus::SkippedUnsupportedText);
    }
    let glyphs: Vec<Glyph> = hits
        .iter()
        .map(|&index| page.text.glyphs[index].clone())
        .collect();
    if glyphs
        .iter()
        .any(|glyph| !matches!(glyph.render_mode, 0..=2) || !is_upright(glyph))
    {
        return Err(ReplacementStatus::SkippedUnsupportedText);
    }
    let (Some(first), Some(last)) = (glyphs.first(), glyphs.last()) else {
        return Ok(None);
    };
    if glyphs
        .iter()
        .any(|glyph| (glyph.origin.1 - first.origin.1).abs() > 0.01)
    {
        return Err(ReplacementStatus::SkippedUnsupportedText);
    }
    let Some(font) = page.fonts.get(&first.font_res_name) else {
        return Err(ReplacementStatus::SkippedUnsupportedFont);
    };
    if page.text.unsupported.iter().any(|unsupported| {
        unsupported.op_index >= first.op_index && unsupported.op_index <= last.op_index
    }) {
        return Err(ReplacementStatus::SkippedUnsupportedText);
    }
    if glyphs.iter().any(|glyph| {
        page.fonts
            .get(&glyph.font_res_name)
            .is_none_or(|other| other.key != font.key)
    }) {
        return Err(ReplacementStatus::SkippedUnsupportedText);
    }
    if glyphs.iter().any(|glyph| glyph.op_index != first.op_index)
        || !selected_operands_are_contiguous(&page.content, first, last)
    {
        return Err(ReplacementStatus::SkippedUnsupportedText);
    }
    let mut text = String::new();
    for glyph in &glyphs {
        let bytes = glyph_bytes(&page.content, glyph).ok_or(ReplacementStatus::SkippedContent)?;
        let Some(unicode) = font.mapping.get(&bytes) else {
            return Err(ReplacementStatus::SkippedAmbiguousMapping);
        };
        let mut chars = unicode.chars();
        let Some(ch) = chars.next() else {
            return Err(ReplacementStatus::SkippedAmbiguousMapping);
        };
        if chars.next().is_some() {
            return Err(ReplacementStatus::SkippedAmbiguousMapping);
        }
        text.push(ch);
    }
    Ok(Some(Selected {
        start: hit_start,
        end: hit_end,
        font_key: font.key.clone(),
        glyphs,
        original_text: Some(text),
    }))
}

#[derive(Debug, Default)]
pub(super) struct ScanResult {
    pub(super) codes: HashMap<char, Vec<CodeCandidate>>,
    pub(super) scanned_pages: usize,
    pub(super) complete: bool,
    pub(super) incomplete: bool,
}

pub(super) fn inventory_codes(
    content: &Content,
    text: &PageText,
    fonts: &HashMap<Vec<u8>, FontDefinition>,
    wanted_key: &FontKey,
    inventory: &mut HashMap<char, Vec<CodeCandidate>>,
) {
    for glyph in &text.glyphs {
        if !matches!(glyph.render_mode, 0..=2) || !is_upright(glyph) {
            continue;
        }
        let Some(font) = fonts.get(&glyph.font_res_name) else {
            continue;
        };
        if font.key != *wanted_key {
            continue;
        }
        let Some(bytes) = glyph_bytes(content, glyph) else {
            continue;
        };
        let Some(unicode) = font.mapping.get(&bytes) else {
            continue;
        };
        let mut chars = unicode.chars();
        let Some(ch) = chars.next() else {
            continue;
        };
        if chars.next().is_some() {
            continue;
        }
        let values = inventory.entry(ch).or_default();
        if !values.iter().any(|candidate| candidate.bytes == bytes) {
            values.push(CodeCandidate {
                bytes,
                font_width: glyph.font_width,
            });
        }
    }
}

pub(super) fn selected_operands_are_contiguous(
    content: &Content,
    first: &Glyph,
    last: &Glyph,
) -> bool {
    let Some(operation) = content.operations.get(first.op_index) else {
        return false;
    };
    if first.op_index != last.op_index {
        return false;
    }
    match operation.operator.as_str() {
        "Tj" => first.operand_index == 0 && last.operand_index == 0,
        "TJ" => {
            let Some(Object::Array(items)) = operation.operands.first() else {
                return false;
            };
            if first.operand_index > last.operand_index
                || last.operand_index >= items.len()
                || !matches!(items.get(first.operand_index), Some(Object::String(..)))
                || !matches!(items.get(last.operand_index), Some(Object::String(..)))
            {
                return false;
            }
            first.operand_index == last.operand_index
                || items[first.operand_index + 1..last.operand_index]
                    .iter()
                    .all(|item| is_tj_number(item) || matches!(item, Object::String(..)))
        }
        _ => false,
    }
}

pub(super) fn selected_original_advance(content: &Content, glyphs: &[Glyph]) -> f64 {
    let mut advance: f64 = glyphs.iter().map(|glyph| glyph.text_advance).sum();
    let Some(first) = glyphs.first() else {
        return advance;
    };
    let Some(last) = glyphs.last() else {
        return advance;
    };
    if first.op_index != last.op_index {
        return advance;
    }
    let Some(operation) = content.operations.get(first.op_index) else {
        return advance;
    };
    let Some(Object::Array(items)) = operation.operands.first() else {
        return advance;
    };
    if operation.operator != "TJ" || first.operand_index >= last.operand_index {
        return advance;
    }
    let context = first;
    for item in &items[first.operand_index + 1..last.operand_index] {
        if let Some(value) = tj_number(item) {
            advance += -value / 1000.0 * context.font_size * context.horizontal_scale;
        }
    }
    advance
}

/// Returns whether a wider replacement would overlap the next glyph.
///
/// Narrower or equal text is always safe: the compensating `TJ` keeps the
/// following glyph at its original position. For wider text, a same-line next
/// glyph gives us the actual available gap and is the primary criterion. If
/// there is no such glyph, `max_width_delta_em` remains only a relative safety
/// fallback against the original run advance, rather than an absolute em
/// threshold.
pub(super) fn layout_overflows(
    page: &PageInfo,
    selected: &Selected,
    delta: f64,
    original_advance: f64,
    context: &Glyph,
    max_width_delta_em: f64,
) -> bool {
    if delta <= 0.0 {
        return false;
    }
    let Some(last) = selected.glyphs.last() else {
        return false;
    };
    let page_scale = if context.text_advance.abs() > f64::EPSILON {
        context.advance.abs() / context.text_advance.abs()
    } else {
        0.0
    };
    let extra = delta * page_scale;
    if let Some(next) = page.text.glyphs.get(selected.end + 1) {
        let same_line = (next.origin.1 - last.origin.1).abs() <= 0.01;
        if same_line {
            let available = (next.origin.0 - last.origin.0 - last.advance).max(0.0);
            return extra > available + 0.01;
        }
    }
    delta > max_width_delta_em * original_advance.abs()
}

pub(super) fn probe_point(glyph: &Glyph, region: &TextRegion) -> bool {
    let (bx, by) = glyph.baseline_dir;
    let (ux, uy) = glyph.ascent_dir;
    let along = glyph.advance / 2.0;
    let up = 0.3 * glyph.font_size_eff;
    let point = (
        glyph.origin.0 + bx * along + ux * up,
        glyph.origin.1 + by * along + uy * up,
    );
    point.0 >= region.x
        && point.0 <= region.x + region.width
        && point.1 >= region.y
        && point.1 <= region.y + region.height
}

pub(super) fn is_upright(glyph: &Glyph) -> bool {
    const EPSILON: f64 = 1e-3;
    (glyph.baseline_dir.0 - 1.0).abs() < EPSILON
        && glyph.baseline_dir.1.abs() < EPSILON
        && glyph.ascent_dir.0.abs() < EPSILON
        // Some generators put the page in a top-down coordinate system with
        // `1 0 0 -1 Tm`. That reflects the ascent axis, but does not rotate
        // or mirror the text's left-to-right baseline.
        && glyph.ascent_dir.1.abs() > EPSILON
}

pub(super) fn valid_region(region: &TextRegion) -> bool {
    !region.id.is_empty()
        && [region.x, region.y, region.width, region.height]
            .iter()
            .all(|value| value.is_finite())
        && region.width > 0.0
        && region.height > 0.0
}

pub(super) fn selected_has_actual_text(
    doc: &Document,
    page_id: ObjectId,
    content: &Content,
    selected_op_index: usize,
) -> bool {
    let resources = page_resource_dicts(doc, page_id);
    let mut actual_stack = Vec::new();
    for (index, operation) in content.operations.iter().enumerate() {
        if index == selected_op_index {
            return actual_stack.iter().any(|actual| *actual);
        }
        match operation.operator.as_str() {
            "BMC" => actual_stack.push(false),
            "BDC" => {
                let actual = match operation.operands.get(1) {
                    Some(Object::Dictionary(dict)) => dict.has(b"ActualText") || dict.has(b"Alt"),
                    Some(Object::Name(name)) => properties_dictionary(doc, &resources, name)
                        .is_some_and(|dict| dict.has(b"ActualText") || dict.has(b"Alt")),
                    _ => false,
                };
                actual_stack.push(actual);
            }
            "EMC" => {
                actual_stack.pop();
            }
            _ => {}
        }
    }
    false
}

pub(super) fn has_semantic_risk(risks: &[ResidualRisk]) -> bool {
    if risks.iter().any(|risk| {
        matches!(
            risk,
            ResidualRisk::Annotation { .. } | ResidualRisk::OptionalContent { .. }
        )
    }) {
        return true;
    }
    false
}

pub(super) fn scan_order(page: u32, page_count: u32) -> Vec<u32> {
    let mut order = Vec::with_capacity(page_count as usize);
    order.push(page);
    for distance in 1..page_count {
        if page + distance < page_count {
            order.push(page + distance);
        }
        if page >= distance {
            order.push(page - distance);
        }
    }
    order
}
