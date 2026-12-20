//! Pruebas de ida y vuelta de `gema_compress` sobre el corpus de PDFs reales
//! en `tests/corpus/*.pdf`.
//!
//! Cualquier PDF que se agregue en `tests/corpus/` entra automáticamente en
//! este test sin modificar el código.

use std::path::{Path, PathBuf};

use gema_compress::{compress, CompressOptions, Profile};
use lopdf::Document;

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

#[test]
fn corpus_compress_profiles_round_trip() {
    let profiles = [Profile::Screen, Profile::Ebook, Profile::Printer];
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

        for profile in profiles {
            let opts = CompressOptions {
                profile,
                ..Default::default()
            };
            let res = match std::panic::catch_unwind(|| compress(&input, &opts)) {
                Ok(Ok(res)) => res,
                Ok(Err(err)) => {
                    failures.push(format!(
                        "{name} [compress:{profile}]: error inesperado: {err}"
                    ));
                    continue;
                }
                Err(_) => {
                    failures.push(format!(
                        "{name} [compress:{profile}]: panic durante compress"
                    ));
                    continue;
                }
            };

            match Document::load_mem(&res.output) {
                Ok(out_doc) => {
                    let out_pages = out_doc.get_pages().len();
                    if out_pages != input_pages {
                        failures.push(format!(
                            "{name} [compress:{profile}]: cambió el número de páginas ({input_pages} -> {out_pages})"
                        ));
                    }
                }
                Err(err) => {
                    failures.push(format!(
                        "{name} [compress:{profile}]: lopdf no pudo abrir la salida: {err}"
                    ));
                }
            }

            if res.output.len() > input.len() {
                failures.push(format!(
                    "{name} [compress:{profile}]: salida más grande que la entrada ({} > {} bytes)",
                    res.output.len(),
                    input.len()
                ));
            }
            eprintln!(
                "{name} [{profile}]: {} -> {} B (pages={input_pages}, images={})",
                input.len(),
                res.output.len(),
                res.report.images.len()
            );
        }
    }

    assert!(
        failures.is_empty(),
        "fallos en gema_compress sobre el corpus:\n{}",
        failures.join("\n")
    );
}
