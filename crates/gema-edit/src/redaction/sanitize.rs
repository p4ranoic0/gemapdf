//! Saneamiento posterior a la decisión atómica; nunca se aplica a un rechazo total.
use crate::{inspect::STRUCTURE_CHILD_KEYS, options::BudgetMeter, EditError};
use lopdf::{Document, Object, ObjectId};
use std::collections::BTreeSet;

pub(super) fn document(
    doc: &mut Document,
    pages: &BTreeSet<ObjectId>,
    meter: &mut BudgetMeter,
) -> Result<(), EditError> {
    doc.trailer.remove(b"Info");
    let catalog = doc
        .catalog_mut()
        .map_err(|e| EditError::Parse(e.to_string()))?;
    catalog.remove(b"Metadata");
    let root = catalog.get(b"StructTreeRoot").ok().cloned();
    if let Some(root) = root {
        let cleaned = structure(doc, root, (None, false), pages, meter, 0, &mut Vec::new())?;
        doc.catalog_mut()
            .map_err(|e| EditError::Parse(e.to_string()))?
            .set("StructTreeRoot", cleaned);
    }
    for &page in pages {
        let dict = doc
            .get_dictionary_mut(page)
            .map_err(|e| EditError::Parse(e.to_string()))?;
        for key in [b"Metadata".as_slice(), b"PieceInfo", b"Thumb"] {
            dict.remove(key);
        }
    }
    Ok(())
}

fn structure(
    doc: &mut Document,
    value: Object,
    context: (Option<ObjectId>, bool),
    pages: &BTreeSet<ObjectId>,
    meter: &mut BudgetMeter,
    depth: usize,
    path: &mut Vec<ObjectId>,
) -> Result<Object, EditError> {
    meter.check_depth(depth).map_err(EditError::LimitExceeded)?;
    meter.touch_object().map_err(EditError::LimitExceeded)?;
    Ok(match value {
        Object::Reference(id) => {
            if path.contains(&id) {
                return Err(EditError::Parse("cyclic structure".into()));
            }
            meter
                .check_depth(path.len() + 1)
                .map_err(EditError::LimitExceeded)?;
            path.push(id);
            let value = doc
                .objects
                .get(&id)
                .cloned()
                .ok_or_else(|| EditError::Parse("missing structure".into()))?;
            let cleaned = structure(doc, value, context, pages, meter, depth, path)?;
            doc.objects.insert(id, cleaned);
            path.pop();
            Object::Reference(id)
        }
        Object::Array(items) => Object::Array(
            items
                .into_iter()
                .map(|item| structure(doc, item, context, pages, meter, depth + 1, path))
                .collect::<Result<_, _>>()?,
        ),
        Object::Dictionary(mut dict) => {
            let page = dict
                .get(b"Pg")
                .ok()
                .and_then(|p| p.as_reference().ok())
                .or(context.0);
            if page.is_none_or(|id| pages.contains(&id)) {
                for key in [b"ActualText".as_slice(), b"Alt", b"E", b"T"] {
                    dict.remove(key);
                }
            }
            for key in STRUCTURE_CHILD_KEYS {
                if let Some(kids) = dict.remove(key) {
                    dict.set(
                        key,
                        structure(
                            doc,
                            kids,
                            (page, key == b"Names"),
                            pages,
                            meter,
                            depth + 1,
                            path,
                        )?,
                    );
                }
            }
            Object::Dictionary(dict)
        }
        Object::Integer(n) => Object::Integer(n),
        Object::String(bytes, format) if context.1 => Object::String(bytes, format),
        _ => return Err(EditError::Parse("malformed structure".into())),
    })
}
