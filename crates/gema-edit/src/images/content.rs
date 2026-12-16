//! Lee Contents sin los descartes silenciosos de get_page_contents.
use super::{resources::resolve, Failure};
use crate::{options::BudgetMeter, stream_read::read_stream_bounded, EditOptions, LimitKind};
use lopdf::{Document, Object, ObjectId};

pub(super) fn streams(
    doc: &Document,
    page: ObjectId,
    meter: &mut BudgetMeter,
) -> Result<Vec<ObjectId>, Failure> {
    meter.touch_object()?;
    let page = doc.get_dictionary(page).map_err(|_| Failure::Content)?;
    let Ok(contents) = page.get(b"Contents") else {
        return Ok(vec![]);
    };
    let (id, object) = resolve(doc, contents, meter)?;
    match object {
        Object::Null => Ok(vec![]),
        Object::Stream(_) => Ok(vec![id.ok_or(Failure::Content)?]),
        Object::Array(items) => items
            .iter()
            .map(|item| {
                let (id, object) = resolve(doc, item, meter)?;
                if !matches!(object, Object::Stream(_)) {
                    return Err(Failure::Content);
                }
                id.ok_or(Failure::Content)
            })
            .collect(),
        _ => Err(Failure::Content),
    }
}

pub(super) fn read(
    doc: &Document,
    page: ObjectId,
    opts: &EditOptions,
    meter: &mut BudgetMeter,
) -> Result<Vec<u8>, Failure> {
    let mut out = Vec::new();
    for (index, id) in streams(doc, page, meter)?.into_iter().enumerate() {
        if index > 0 {
            out.push(b'\n');
        }
        let page_left = opts.max_decompressed_bytes.saturating_sub(out.len());
        let call_left = meter.remaining_bytes().saturating_sub(out.len());
        let (cap, kind) = if call_left < page_left {
            (call_left, LimitKind::TotalDecompressedBytes)
        } else {
            (page_left, LimitKind::DecompressedBytes)
        };
        let part = match read_stream_bounded(doc, id, cap, meter) {
            Err(crate::stream_read::StreamReadError::TooLarge) => {
                return Err(Failure::Budget(kind))
            }
            other => other?,
        };
        out.extend_from_slice(&part);
        if out.len() > opts.max_decompressed_bytes {
            return Err(Failure::Budget(LimitKind::DecompressedBytes));
        }
    }
    meter.charge_bytes(out.len())?;
    Ok(out)
}
