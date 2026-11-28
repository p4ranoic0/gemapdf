//! Reescritura del operador de texto seleccionado y verificación posterior.

use super::*;

#[derive(Debug, Clone, Copy)]
pub(super) struct SelectionSpan {
    pub(super) op_index: usize,
    pub(super) first_operand_index: usize,
    pub(super) first_start: usize,
    pub(super) last_operand_index: usize,
    pub(super) last_end: usize,
}

pub(super) fn rewrite_selected(
    operations: &[Operation],
    span: SelectionSpan,
    new_bytes: &[u8],
    tj_delta: f64,
) -> Option<Vec<Operation>> {
    let mut output = Vec::with_capacity(operations.len());
    for (index, operation) in operations.iter().enumerate() {
        if index != span.op_index {
            output.push(operation.clone());
            continue;
        }
        if matches!(operation.operator.as_str(), "'" | "\"") {
            return None;
        }
        match operation.operator.as_str() {
            "Tj" => {
                let Object::String(bytes, format) = operation.operands.first()? else {
                    return None;
                };
                if span.first_operand_index != 0
                    || span.last_operand_index != 0
                    || span.last_end > bytes.len()
                    || span.first_start > span.last_end
                {
                    return None;
                }
                let mut array = Vec::new();
                push_string(&mut array, &bytes[..span.first_start], *format);
                array.push(Object::String(new_bytes.to_vec(), *format));
                push_delta(&mut array, tj_delta);
                push_string(&mut array, &bytes[span.last_end..], *format);
                output.push(Operation::new("TJ", vec![Object::Array(array)]));
            }
            "TJ" => {
                let Object::Array(items) = operation.operands.first()? else {
                    return None;
                };
                if span.first_operand_index > span.last_operand_index
                    || span.last_operand_index >= items.len()
                {
                    return None;
                }
                let Object::String(first_bytes, first_format) =
                    items.get(span.first_operand_index)?
                else {
                    return None;
                };
                let Object::String(last_bytes, last_format) = items.get(span.last_operand_index)?
                else {
                    return None;
                };
                if span.first_start > first_bytes.len()
                    || span.last_end > last_bytes.len()
                    || (span.first_operand_index == span.last_operand_index
                        && span.first_start > span.last_end)
                    || (span.first_operand_index < span.last_operand_index
                        && !items[span.first_operand_index + 1..span.last_operand_index]
                            .iter()
                            .all(|item| is_tj_number(item) || matches!(item, Object::String(..))))
                {
                    return None;
                }
                let mut array = Vec::new();
                for (i, item) in items.iter().enumerate() {
                    if i < span.first_operand_index || i > span.last_operand_index {
                        array.push(item.clone());
                    } else if i == span.first_operand_index {
                        push_string(&mut array, &first_bytes[..span.first_start], *first_format);
                        array.push(Object::String(new_bytes.to_vec(), *first_format));
                        push_delta(&mut array, tj_delta);
                        if span.first_operand_index == span.last_operand_index {
                            push_string(&mut array, &first_bytes[span.last_end..], *first_format);
                        }
                    } else if i == span.last_operand_index {
                        push_string(&mut array, &last_bytes[span.last_end..], *last_format);
                    } else {
                        debug_assert!(is_tj_number(item) || matches!(item, Object::String(..)));
                    }
                }
                output.push(Operation::new("TJ", vec![Object::Array(array)]));
            }
            _ => return None,
        }
    }
    Some(output)
}

pub(super) fn is_tj_number(object: &Object) -> bool {
    matches!(object, Object::Integer(_) | Object::Real(_))
}

pub(super) fn tj_number(object: &Object) -> Option<f64> {
    match object {
        Object::Integer(value) => Some(*value as f64),
        Object::Real(value) => Some(f64::from(*value)),
        _ => None,
    }
}

pub(super) fn push_string(array: &mut Vec<Object>, bytes: &[u8], format: StringFormat) {
    if !bytes.is_empty() {
        array.push(Object::String(bytes.to_vec(), format));
    }
}

pub(super) fn push_delta(array: &mut Vec<Object>, delta: f64) {
    if delta.abs() > f64::EPSILON {
        array.push(Object::Real(delta as f32));
    }
}

pub(super) fn glyph_bytes(content: &Content, glyph: &Glyph) -> Option<Vec<u8>> {
    let operation = content.operations.get(glyph.op_index)?;
    let item = if operation.operator == "TJ" {
        match operation.operands.first()? {
            Object::Array(items) => items.get(glyph.operand_index)?,
            _ => return None,
        }
    } else {
        operation.operands.get(glyph.operand_index)?
    };
    let Object::String(bytes, _) = item else {
        return None;
    };
    bytes
        .get(glyph.byte_offset..glyph.byte_offset + usize::from(glyph.code_len))
        .map(ToOwned::to_owned)
}

pub(super) fn verify_suffix(
    before: &PageText,
    after: &PageText,
    start: usize,
    end: usize,
    new_count: usize,
) -> bool {
    if before.glyphs.len() < end + 1 || after.glyphs.len() < start + new_count {
        return true;
    }
    let suffix = &before.glyphs[end + 1..];
    let after_suffix_start = start + new_count;
    if after.glyphs.len() < after_suffix_start + suffix.len() {
        return false;
    }
    suffix
        .iter()
        .zip(&after.glyphs[after_suffix_start..])
        .all(|(old, new)| {
            old.code == new.code
                && old.code_len == new.code_len
                && old.font_res_name == new.font_res_name
                && old.render_mode == new.render_mode
                && (old.origin.0 - new.origin.0).abs() <= 0.01
                && (old.origin.1 - new.origin.1).abs() <= 0.01
        })
}
