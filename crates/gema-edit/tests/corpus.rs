//! Pruebas de ida y vuelta de `gema_edit` sobre el corpus de PDFs reales en
//! `tests/corpus/*.pdf`.
//!
//! Cualquier PDF que se agregue en `tests/corpus/` entra automáticamente en
//! estos tests sin modificar el código.

use std::path::{Path, PathBuf};

use gema_edit::{
    arrange_pages, edit_images, list_images, remove_text_glyphs, EditOptions, ImageEdit,
    ImageEditStatus, PageSpec, Rect, Rotation, TextRegion,
};
use lopdf::{Document, Object};

const RECT_TOLERANCE: f64 = 0.01;

fn corpus_pdfs() -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus");
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| {
            panic!(
                "no se pudo leer el directorio del corpus {}: {e}",
                dir.display()
            )
        })
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            (path.extension().and_then(|e| e.to_str()) == Some("pdf")).then_some(path)
        })
        .collect();
    paths.sort();
    assert!(
        !paths.is_empty(),
        "no se encontraron archivos .pdf en {}",
        dir.display()
    );
    paths
}

fn rect_close(actual: Rect, expected: Rect) -> bool {
    [
        (actual.x, expected.x),
        (actual.y, expected.y),
        (actual.width, expected.width),
        (actual.height, expected.height),
    ]
    .into_iter()
    .all(|(a, b)| (a - b).abs() < RECT_TOLERANCE)
}

fn object_as_f64(obj: &Object) -> Option<f64> {
    match obj {
        Object::Integer(v) => Some(*v as f64),
        Object::Real(v) => Some(f64::from(*v)),
        _ => None,
    }
}

/// Calcula la mitad superior de la página 1 usando su `/MediaBox` (heredado si
/// hace falta), con respaldo A4 si no estuviera presente.
fn first_page_top_half(doc: &Document) -> TextRegion {
    let (mut x0, mut y0, mut x1, mut y1) = (0.0, 0.0, 595.0, 842.0);
    if let Some(&page_id) = doc.get_pages().get(&1) {
        let mut cursor = Some(page_id);
        let mut hops = 0;
        while let Some(id) = cursor {
            if hops > 16 {
                break;
            }
            hops += 1;
            let Ok(dict) = doc.get_dictionary(id) else {
                break;
            };
            if let Ok(mb_obj) = dict.get(b"MediaBox") {
                let resolved = match mb_obj {
                    Object::Reference(r) => doc.get_object(*r).ok(),
                    other => Some(other),
                };
                if let Some(Object::Array(arr)) = resolved {
                    if arr.len() == 4 {
                        if let (Some(a), Some(b), Some(c), Some(d)) = (
                            object_as_f64(&arr[0]),
                            object_as_f64(&arr[1]),
                            object_as_f64(&arr[2]),
                            object_as_f64(&arr[3]),
                        ) {
                            x0 = a.min(c);
                            y0 = b.min(d);
                            x1 = a.max(c);
                            y1 = b.max(d);
                            break;
                        }
                    }
                }
            }
            cursor = dict.get(b"Parent").ok().and_then(|p| p.as_reference().ok());
        }
    }
    let width = (x1 - x0).max(1.0);
    let height = ((y1 - y0) / 2.0).max(1.0);
    TextRegion {
        id: "top-half-page-1".to_string(),
        page: 0,
        x: x0,
        y: y0 + height,
        width,
        height,
    }
}

#[test]
fn corpus_images_list_move_and_delete() {
    let opts = EditOptions::default();
    let mut failures = Vec::new();

    for path in corpus_pdfs() {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("<desconocido>");
        let input = std::fs::read(&path)
            .unwrap_or_else(|e| panic!("{name}: no se pudo leer el archivo: {e}"));

        let images = match std::panic::catch_unwind(|| list_images(&input, &opts)) {
            Ok(Ok(images)) => images,
            Ok(Err(err)) => {
                failures.push(format!("{name} [list_images]: error inesperado: {err}"));
                continue;
            }
            Err(_) => {
                failures.push(format!("{name} [list_images]: panic"));
                continue;
            }
        };

        if images.is_empty() {
            eprintln!("{name} [images]: 0 imágenes listadas");
            continue;
        }
        eprintln!(
            "{name} [images]: {} imágenes listadas (primera: page={} idx={} name={:?} rect={:?})",
            images.len(),
            images[0].page,
            images[0].index,
            images[0].name,
            images[0].rect
        );

        let first = &images[0];
        let moved_target = Rect {
            x: first.rect.x + 10.0,
            y: first.rect.y - 10.0,
            width: first.rect.width,
            height: first.rect.height,
        };
        let move_edit = ImageEdit {
            page: first.page,
            index: first.index,
            expected: first.rect,
            target: Some(moved_target),
        };

        let mut working_pdf = input.clone();
        let mut working_count = images.len();
        let mut delete_target = (first.page, first.index, first.rect);

        match std::panic::catch_unwind(|| edit_images(&input, &[move_edit], &opts)) {
            Ok(Ok(res)) => {
                let status = res.report.edits[0].status;
                eprintln!("{name} [edit_images:move]: {}", status.as_str());
                if status == ImageEditStatus::Applied {
                    if let Err(err) = Document::load_mem(&res.output) {
                        failures.push(format!(
                            "{name} [edit_images:move]: lopdf no pudo abrir la salida: {err}"
                        ));
                    } else {
                        match list_images(&res.output, &opts) {
                            Ok(after_move) => {
                                if let Some(moved) = after_move
                                    .iter()
                                    .find(|img| img.page == first.page && img.index == first.index)
                                {
                                    if !rect_close(moved.rect, moved_target) {
                                        failures.push(format!(
                                            "{name} [edit_images:move]: rect esperado {moved_target:?}, obtenido {:?}",
                                            moved.rect
                                        ));
                                    } else {
                                        working_pdf = res.output;
                                        working_count = after_move.len();
                                        delete_target = (moved.page, moved.index, moved.rect);
                                    }
                                } else {
                                    failures.push(format!(
                                        "{name} [edit_images:move]: la imagen ({}, {}) desapareció tras moverla",
                                        first.page, first.index
                                    ));
                                }
                            }
                            Err(err) => {
                                failures.push(format!(
                                    "{name} [edit_images:move -> list_images]: error: {err}"
                                ));
                            }
                        }
                    }
                } else if !status.as_str().starts_with("skipped_") {
                    failures.push(format!(
                        "{name} [edit_images:move]: estado inesperado {}",
                        status.as_str()
                    ));
                }
            }
            Ok(Err(err)) => {
                failures.push(format!(
                    "{name} [edit_images:move]: error inesperado: {err}"
                ));
            }
            Err(_) => {
                failures.push(format!("{name} [edit_images:move]: panic"));
            }
        }

        let delete_edit = ImageEdit {
            page: delete_target.0,
            index: delete_target.1,
            expected: delete_target.2,
            target: None,
        };
        match std::panic::catch_unwind(|| edit_images(&working_pdf, &[delete_edit], &opts)) {
            Ok(Ok(res)) => {
                let status = res.report.edits[0].status;
                eprintln!("{name} [edit_images:delete]: {}", status.as_str());
                if status == ImageEditStatus::Applied {
                    if let Err(err) = Document::load_mem(&res.output) {
                        failures.push(format!(
                            "{name} [edit_images:delete]: lopdf no pudo abrir la salida: {err}"
                        ));
                    } else {
                        match list_images(&res.output, &opts) {
                            Ok(after_delete) => {
                                if after_delete.len() + 1 != working_count {
                                    failures.push(format!(
                                        "{name} [edit_images:delete]: se esperaban {} imágenes, hay {}",
                                        working_count - 1,
                                        after_delete.len()
                                    ));
                                }
                            }
                            Err(err) => {
                                failures.push(format!(
                                    "{name} [edit_images:delete -> list_images]: error: {err}"
                                ));
                            }
                        }
                    }
                } else if !status.as_str().starts_with("skipped_") {
                    failures.push(format!(
                        "{name} [edit_images:delete]: estado inesperado {}",
                        status.as_str()
                    ));
                }
            }
            Ok(Err(err)) => {
                failures.push(format!(
                    "{name} [edit_images:delete]: error inesperado: {err}"
                ));
            }
            Err(_) => {
                failures.push(format!("{name} [edit_images:delete]: panic"));
            }
        }
    }

    assert!(
        failures.is_empty(),
        "fallos en imágenes del corpus:\n{}",
        failures.join("\n")
    );
}

#[test]
fn corpus_remove_text_glyphs_top_half_page_1() {
    let mut failures = Vec::new();

    for path in corpus_pdfs() {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("<desconocido>");
        let input = std::fs::read(&path)
            .unwrap_or_else(|e| panic!("{name}: no se pudo leer el archivo: {e}"));
        let input_doc = Document::load_mem(&input)
            .unwrap_or_else(|e| panic!("{name}: lopdf no pudo abrir la entrada: {e}"));
        let input_pages = input_doc.get_pages().len();
        let region = first_page_top_half(&input_doc);

        match std::panic::catch_unwind(|| remove_text_glyphs(&input, &[region])) {
            Ok(Ok(res)) => {
                if res.regions.len() != 1 {
                    failures.push(format!(
                        "{name} [remove_text_glyphs]: se esperaba 1 informe de región, hubo {}",
                        res.regions.len()
                    ));
                    continue;
                }
                eprintln!(
                    "{name} [remove_text_glyphs]: status={} removed_glyphs={}",
                    res.regions[0].status.as_str(),
                    res.regions[0].removed_glyphs
                );
                match Document::load_mem(&res.output) {
                    Ok(out_doc) => {
                        let out_pages = out_doc.get_pages().len();
                        if out_pages != input_pages {
                            failures.push(format!(
                                "{name} [remove_text_glyphs]: cambió el número de páginas ({input_pages} -> {out_pages})"
                            ));
                        }
                    }
                    Err(err) => {
                        failures.push(format!(
                            "{name} [remove_text_glyphs]: lopdf no pudo abrir la salida: {err}"
                        ));
                    }
                }
            }
            Ok(Err(err)) => {
                failures.push(format!(
                    "{name} [remove_text_glyphs]: error inesperado: {err}"
                ));
            }
            Err(_) => {
                failures.push(format!("{name} [remove_text_glyphs]: panic"));
            }
        }
    }

    assert!(
        failures.is_empty(),
        "fallos en remove_text_glyphs sobre el corpus:\n{}",
        failures.join("\n")
    );
}

#[test]
fn corpus_arrange_pages_reversed() {
    let opts = EditOptions::default();
    let mut failures = Vec::new();

    for path in corpus_pdfs() {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("<desconocido>");
        let input = std::fs::read(&path)
            .unwrap_or_else(|e| panic!("{name}: no se pudo leer el archivo: {e}"));
        let input_doc = Document::load_mem(&input)
            .unwrap_or_else(|e| panic!("{name}: lopdf no pudo abrir la entrada: {e}"));
        let page_count = input_doc.get_pages().len() as u32;
        assert!(page_count > 0, "{name}: el PDF no tiene páginas");

        let plan: Vec<PageSpec> = (0..page_count)
            .rev()
            .map(|source| PageSpec {
                source,
                rotate: Rotation::R0,
            })
            .collect();

        match std::panic::catch_unwind(|| arrange_pages(&input, &plan, &opts)) {
            Ok(Ok(res)) => {
                if res.report.pages_out != page_count {
                    failures.push(format!(
                        "{name} [arrange_pages]: report.pages_out = {}, esperado {page_count}",
                        res.report.pages_out
                    ));
                }
                match Document::load_mem(&res.output) {
                    Ok(out_doc) => {
                        let out_pages = out_doc.get_pages().len() as u32;
                        if out_pages != page_count {
                            failures.push(format!(
                                "{name} [arrange_pages]: lopdf contó {out_pages} páginas, esperado {page_count}"
                            ));
                        }
                    }
                    Err(err) => {
                        failures.push(format!(
                            "{name} [arrange_pages]: lopdf no pudo abrir la salida: {err}"
                        ));
                    }
                }
            }
            Ok(Err(err)) => {
                failures.push(format!("{name} [arrange_pages]: error inesperado: {err}"));
            }
            Err(_) => {
                failures.push(format!("{name} [arrange_pages]: panic"));
            }
        }
    }

    assert!(
        failures.is_empty(),
        "fallos en arrange_pages sobre el corpus:\n{}",
        failures.join("\n")
    );
}
