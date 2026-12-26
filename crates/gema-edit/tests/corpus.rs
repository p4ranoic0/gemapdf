//! Pruebas de ida y vuelta de `gema_edit` sobre el corpus de PDFs reales en
//! `tests/corpus/*.pdf`.
//!
//! Cualquier PDF que se agregue en `tests/corpus/` entra automáticamente en
//! estos tests sin modificar el código.

use std::path::{Path, PathBuf};

use gema_edit::{
    arrange_pages, decrypt, edit_images, encrypt, list_images, remove_text_glyphs, EditOptions,
    ImageEdit, ImageEditStatus, PageSpec, Rect, Rotation, TextRegion,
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

type MarkedContent = Vec<(String, Vec<Object>)>;

// Observador independiente de list_images: compone cada cm y mantiene las
// pilas de estado gráfico y marked content por separado.
fn chrome_content_state(input: &[u8]) -> (Vec<[f64; 6]>, MarkedContent) {
    let doc = Document::load_mem(input).unwrap();
    let mut matrices = Vec::new();
    let mut marked = Vec::new();
    for page in doc.get_pages().values() {
        let mut ctm = [1., 0., 0., 1., 0., 0.];
        let mut stack = Vec::new();
        let mut depth = 0;
        for op in doc.get_and_decode_page_content(*page).unwrap().operations {
            match op.operator.as_str() {
                "q" => stack.push(ctm),
                "Q" => ctm = stack.pop().unwrap(),
                "cm" => {
                    let v: Vec<_> = op
                        .operands
                        .iter()
                        .map(|o| object_as_f64(o).unwrap())
                        .collect();
                    let [a, b, c, d, e, f] = ctm;
                    ctm = [
                        v[0] * a + v[1] * c,
                        v[0] * b + v[1] * d,
                        v[2] * a + v[3] * c,
                        v[2] * b + v[3] * d,
                        v[4] * a + v[5] * c + e,
                        v[4] * b + v[5] * d + f,
                    ];
                }
                "Do" => matrices.push(ctm),
                "BMC" | "BDC" | "EMC" => {
                    if op.operator == "EMC" {
                        assert!(depth > 0);
                        depth -= 1;
                    } else {
                        depth += 1;
                    }
                    marked.push((op.operator, op.operands));
                }
                _ => {}
            }
        }
        assert!(stack.is_empty());
        assert_eq!(depth, 0);
    }
    (matrices, marked)
}

#[test]
fn chrome_all_images_move_resize_delete_preserving_orientation_and_tags() {
    let opts = EditOptions::default();
    for name in ["chrome-arial.pdf", "chrome-headless.pdf"] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/corpus")
            .join(name);
        let input = std::fs::read(path).unwrap();
        let images = list_images(&input, &opts).unwrap();
        assert_eq!(images.len(), 3, "{name}");
        let (matrices, tags) = chrome_content_state(&input);
        assert_eq!(matrices.len(), images.len());
        for (i, image) in images.iter().enumerate() {
            let expected = [
                Rect {
                    x: 66.,
                    y: 275.67,
                    width: 216.,
                    height: 162.,
                },
                Rect {
                    x: 351.75,
                    y: 289.92,
                    width: 139.5,
                    height: 140.25,
                },
                Rect {
                    x: 58.5,
                    y: if name == "chrome-arial.pdf" {
                        523.92
                    } else {
                        524.67
                    },
                    width: 240.,
                    height: 150.,
                },
            ][i];
            assert!(rect_close(image.rect, expected), "{name}: {image:?}");
            for target in [
                Some(Rect {
                    x: image.rect.x + 10.,
                    y: image.rect.y - 10.,
                    ..image.rect
                }),
                Some(Rect {
                    width: image.rect.width * 0.8,
                    height: image.rect.height * 1.1,
                    ..image.rect
                }),
                None,
            ] {
                let edit = ImageEdit {
                    page: image.page,
                    index: image.index,
                    expected: image.rect,
                    target,
                };
                let result = edit_images(&input, &[edit], &opts).unwrap();
                assert_eq!(
                    result.report.edits[0].status,
                    ImageEditStatus::Applied,
                    "{name}: {image:?}"
                );
                let after = list_images(&result.output, &opts).unwrap();
                let (after_matrices, after_tags) = chrome_content_state(&result.output);
                assert_eq!(after_tags, tags, "{name}: marked content changed");
                let mut expected_matrices = matrices.clone();
                if let Some(target) = target {
                    assert_eq!(after.len(), 3);
                    assert_eq!(after_matrices.len(), expected_matrices.len());
                    assert!(
                        rect_close(after[i].rect, target),
                        "{name}: {:?} != {target:?}",
                        after[i].rect
                    );
                    if target.width == image.rect.width && target.height == image.rect.height {
                        assert!((after[i].rect.x - image.rect.x - 10.).abs() < 1e-9);
                        assert!((after[i].rect.y - image.rect.y + 10.).abs() < 1e-9);
                        assert!((after[i].rect.width - image.rect.width).abs() < 1e-9);
                        assert!((after[i].rect.height - image.rect.height).abs() < 1e-9);
                    }
                    let sx = target.width / image.rect.width;
                    let sy = target.height / image.rect.height;
                    let [a, b, c, d, e, f] = matrices[i];
                    // Escalas positivas conservan orientación, incluida la
                    // inversión que ya traía la imagen en el PDF original.
                    expected_matrices[i] = [
                        a * sx,
                        b * sy,
                        c * sx,
                        d * sy,
                        target.x + (e - image.rect.x) * sx,
                        target.y + (f - image.rect.y) * sy,
                    ];
                } else {
                    assert_eq!(after.len(), 2);
                    expected_matrices.remove(i);
                    assert_eq!(after_matrices.len(), expected_matrices.len());
                }
                for (actual, expected) in after_matrices.iter().zip(&expected_matrices) {
                    assert!(
                        actual
                            .iter()
                            .zip(expected)
                            .all(|(a, e)| (a - e).abs() < RECT_TOLERANCE),
                        "{name}: {actual:?} != {expected:?}"
                    );
                }
            }
        }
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

        if matches!(name, "chrome-arial.pdf" | "chrome-headless.pdf") {
            assert_eq!(images.len(), 3, "{name}: Chrome must list all three images");
        }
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

#[test]
fn corpus_redact_text_regions() {
    for path in corpus_pdfs() {
        let input = std::fs::read(&path).unwrap();
        let doc = Document::load_mem(&input).unwrap();
        let region = first_page_top_half(&doc);
        let result = gema_edit::redact_text_regions(&input, &[region]).unwrap();
        assert_eq!(result.pages.len(), 1);
        let page = &result.pages[0];
        assert_eq!(page.page, 0);
        match page.status {
            gema_edit::PageRedactionStatus::Redacted => {
                assert!(page.reasons.is_empty());
                assert_ne!(result.output, input);
                assert_eq!(
                    Document::load_mem(&result.output)
                        .unwrap()
                        .get_pages()
                        .len(),
                    doc.get_pages().len()
                );
            }
            gema_edit::PageRedactionStatus::NeedsRaster => {
                assert!(!page.reasons.is_empty());
                assert_eq!(result.output, input);
            }
            _ => panic!("estado desconocido"),
        }
        eprintln!(
            "REDACTION {}: {:?} {:?}",
            path.file_name().unwrap().to_string_lossy(),
            page.status,
            page.reasons
        );
    }
}

/// Cajas de la primera línea del párrafo obtenidas con pdftotext -bbox-layout;
/// página 1, origen inferior izquierdo. Type 3 usa una franja sin el renglón vecino.
#[test]
fn corpus_redact_paragraph_line() {
    for path in corpus_pdfs() {
        let name = path.file_name().unwrap().to_str().unwrap();
        let (x, y, width, height) = match name {
            "chrome-arial.pdf" => (56.749998, 721.58999, 476.586051, 12.783476),
            "chrome-headless.pdf" | "qpdf-objstm.pdf" => (56.749998, 721.16998, 466.74691, 13.5),
            "jpx-cmyk-tiled.pdf" => (49.75, 739.473, 385.104, 10.675),
            "qpdf-linearized.pdf" | "qpdf-uncompressed.pdf" | "reportlab.pdf" => {
                (49.75, 741.3628, 367.977, 10.675)
            }
            "quartz-pdfkit.pdf" => (49.75, 739.429, 434.318, 13.458),
            _ => continue, // Los PDFs nuevos siguen cubiertos por la prueba general del corpus.
        };
        let region = TextRegion {
            id: "paragraph-line".into(),
            page: 0,
            x,
            y,
            width,
            height,
        };
        let input = std::fs::read(&path).unwrap();
        let before = remove_text_glyphs(&input, std::slice::from_ref(&region)).unwrap();
        let result = gema_edit::redact_text_regions(&input, &[region]).unwrap();
        let page = &result.pages[0];
        let type3 = matches!(name, "chrome-headless.pdf" | "qpdf-objstm.pdf");
        assert_eq!(
            page.status,
            if type3 {
                gema_edit::PageRedactionStatus::NeedsRaster
            } else {
                gema_edit::PageRedactionStatus::Redacted
            },
            "{name}: {:?}",
            page.reasons
        );
        if type3 {
            assert_eq!(result.output, input);
            assert!(page.reasons.contains(&"type3_font".into()));
        } else {
            assert!(page.reasons.is_empty(), "{name}: {:?}", page.reasons);
            assert!(before.regions[0].removed_glyphs > 0);
            // El recuadro se añade sobre exactamente el contenido verificado por el borrador.
            let erased = Document::load_mem(&before.output).unwrap();
            let out = Document::load_mem(&result.output).unwrap();
            assert_eq!(
                out.extract_text(&[1]).unwrap(),
                erased.extract_text(&[1]).unwrap(),
                "{name}"
            );
            assert!(
                out.extract_text(&[1])
                    .unwrap()
                    .contains(if name == "jpx-cmyk-tiled.pdf" {
                        "Prueba"
                    } else {
                        "Informe"
                    }),
                "{name}"
            );
        }
        eprintln!(
            "LINE_REDACTION {name}: {:?} {:?} glyphs={}",
            page.status, page.reasons, before.regions[0].removed_glyphs
        );
    }
}

#[test]
fn corpus_survives_encryption_and_decryption() {
    let opts = EditOptions::default();
    for path in corpus_pdfs() {
        let input = std::fs::read(&path).unwrap();
        let sealed = encrypt(&input, "clave ñ", &opts).unwrap();
        let output = decrypt(&sealed, "clave ñ", &opts).unwrap();
        let before = Document::load_mem(&input).unwrap();
        let after = Document::load_mem(&output).unwrap();
        let (old, new) = (before.get_pages(), after.get_pages());
        assert_eq!(old.len(), new.len(), "{}", path.display());
        for (number, id) in &old {
            assert_eq!(
                before.get_page_content(*id).unwrap(),
                after.get_page_content(new[number]).unwrap(),
                "{} página {number}",
                path.display()
            );
        }
    }
}
