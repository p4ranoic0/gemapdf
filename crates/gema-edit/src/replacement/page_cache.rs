//! Carga y caché de páginas y fuentes durante el barrido.

use super::*;

pub(super) fn cached_fonts(
    doc: &Document,
    page_id: ObjectId,
    cache: &mut ScanCache,
) -> Result<HashMap<Vec<u8>, FontDefinition>, PageLoadError> {
    if let Some(fonts) = cache.fonts.get(&page_id) {
        return Ok(fonts.clone());
    }
    let fonts = font_definitions(doc, page_id).map_err(|_| PageLoadError::Content)?;
    cache.fonts.insert(page_id, fonts.clone());
    Ok(fonts)
}

pub(super) fn cached_page_info(
    doc: &Document,
    page_id: ObjectId,
    opts: &EditOptions,
    meter: &mut BudgetMeter,
    cache: &mut ScanCache,
) -> Result<usize, PageLoadError> {
    if let Some(&page_index) = cache.page_indices.get(&page_id) {
        return Ok(page_index);
    }
    let fonts = cached_fonts(doc, page_id, cache)?;
    let content_bytes =
        read_page_content_bounded(doc, page_id, opts, meter).map_err(|error| match error {
            StreamReadError::Budget(kind) => PageLoadError::Budget(kind),
            _ => PageLoadError::Content,
        })?;
    let content = Content::decode(&content_bytes).map_err(|_| PageLoadError::Content)?;
    let text = interpret_content(doc, page_id, &content).map_err(|_| PageLoadError::Content)?;
    let page_index = cache.pages.len();
    cache.pages.push(Some(PageInfo {
        content,
        text,
        fonts,
    }));
    cache.page_indices.insert(page_id, page_index);
    Ok(page_index)
}
