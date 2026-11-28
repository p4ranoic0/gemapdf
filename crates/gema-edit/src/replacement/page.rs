//! Inspección y geometría de la página, y utilidades sobre objetos del documento.

use super::*;

pub(super) fn inspect_page(
    doc: &Document,
    page_id: ObjectId,
    replacement: &TextReplacement,
    content: &Content,
    meter: &mut BudgetMeter,
) -> (Vec<ResidualRisk>, Vec<InspectionGap>) {
    let page = replacement.region.page;
    let mut inspector = Inspector::new(doc, meter);
    let resources = inspector.resources(page_id, page);
    inspector.inspect_marked_content(content, &resources, page);
    inspector.inspect_form_xobjects(content, &resources, page);
    if let Ok(page_dict) = doc.get_dictionary(page_id) {
        inspector.inspect_annotations(page_dict, page, &[&replacement.region]);
    } else {
        inspector.gap(GapReason::BrokenReference, Some(page), "page dictionary");
    }
    inspector.inspect_shared_content(
        doc.get_page_contents(page_id).as_slice(),
        page,
        &doc.get_pages(),
    );
    (inspector.risks, inspector.gaps)
}

pub(super) fn page_resource_dicts(doc: &Document, page_id: ObjectId) -> Vec<&lopdf::Dictionary> {
    let mut resources = Vec::new();
    let mut current = Some(page_id);
    let mut seen = HashSet::new();
    while let Some(id) = current {
        if !seen.insert(id) {
            break;
        }
        let Ok(page) = doc.get_dictionary(id) else {
            break;
        };
        if let Ok(value) = page.get(b"Resources") {
            let resolved = doc.dereference(value).ok().map(|(_, object)| object);
            if let Some(dict) = resolved.and_then(|object| object.as_dict().ok()) {
                resources.push(dict);
            }
        }
        current = page
            .get(b"Parent")
            .ok()
            .and_then(|object| object.as_reference().ok());
    }
    resources
}

pub(super) fn properties_dictionary<'a>(
    doc: &'a Document,
    resources: &[&'a lopdf::Dictionary],
    name: &[u8],
) -> Option<&'a lopdf::Dictionary> {
    for resource in resources {
        let Ok(properties) = resource.get(b"Properties") else {
            continue;
        };
        let Some(properties) = doc
            .dereference(properties)
            .ok()
            .and_then(|(_, object)| object.as_dict().ok())
        else {
            continue;
        };
        let Ok(value) = properties.get(name) else {
            continue;
        };
        let Some(value) = doc.dereference(value).ok().map(|(_, object)| object) else {
            continue;
        };
        if let Ok(dict) = value.as_dict() {
            return Some(dict);
        }
    }
    None
}

pub(super) fn plain_page_geometry(doc: &Document, page_id: ObjectId) -> bool {
    let rotate: i64 = inherited(doc, page_id, b"Rotate")
        .and_then(|object| object.as_i64().ok())
        .unwrap_or(0);
    if rotate.rem_euclid(360) != 0 {
        return false;
    }
    let Some(media) = inherited(doc, page_id, b"MediaBox").and_then(lower_left) else {
        return false;
    };
    if media.0.abs() > 0.01 || media.1.abs() > 0.01 {
        return false;
    }
    inherited(doc, page_id, b"CropBox")
        .map(|object| {
            lower_left(object).is_some_and(|point| point.0.abs() <= 0.01 && point.1.abs() <= 0.01)
        })
        .unwrap_or(true)
}

pub(super) fn inherited<'a>(
    doc: &'a Document,
    page_id: ObjectId,
    name: &[u8],
) -> Option<&'a Object> {
    let mut current = Some(page_id);
    let mut visited = HashSet::new();
    while let Some(id) = current {
        if !visited.insert(id) {
            return None;
        }
        let node = doc.get_dictionary(id).ok()?;
        if let Ok(value) = node.get(name) {
            return doc.dereference(value).ok().map(|(_, value)| value);
        }
        current = node
            .get(b"Parent")
            .ok()
            .and_then(|value| value.as_reference().ok());
    }
    None
}

pub(super) fn lower_left(object: &Object) -> Option<(f64, f64)> {
    let values = object.as_array().ok()?;
    if values.len() != 4 {
        return None;
    }
    let number = |value: &Object| match value {
        Object::Integer(value) => Some(*value as f64),
        Object::Real(value) => Some(f64::from(*value)),
        _ => None,
    };
    Some((number(&values[0])?, number(&values[1])?))
}

pub(super) fn set_contents(doc: &mut Document, page_id: ObjectId, contents: Object) {
    if let Ok(page) = doc.get_dictionary_mut(page_id) {
        page.set("Contents", contents);
    }
}

pub(super) fn is_referenced(doc: &Document, target: ObjectId) -> bool {
    doc.objects
        .values()
        .any(|object| references(object, target))
}

pub(super) fn references(object: &Object, target: ObjectId) -> bool {
    match object {
        Object::Reference(id) => *id == target,
        Object::Array(items) => items.iter().any(|item| references(item, target)),
        Object::Dictionary(dict) => dict.iter().any(|(_, value)| references(value, target)),
        Object::Stream(stream) => stream
            .dict
            .iter()
            .any(|(_, value)| references(value, target)),
        _ => false,
    }
}

pub(super) fn dedup_sort<T: Ord>(values: &mut Vec<T>) {
    values.sort();
    values.dedup();
}
