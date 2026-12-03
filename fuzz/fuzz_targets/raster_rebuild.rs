#![no_main]
//! El módulo privado se incluye como en el test de integración: no expone API.
//! Un prefijo/padding fijo supera ambos filtros baratos incluso con mutaciones
//! pequeñas. Los bytes arbitrarios SIEMPRE llegan al tokenizador/detector.
#[path = "../../crates/gema-compress/src/raster_rebuild.rs"]
mod raster_rebuild;

use libfuzzer_sys::fuzz_target;
use lopdf::{dictionary, Dictionary, Document, Object, Stream};

fuzz_target!(|data: &[u8]| {
    if data.len() > 1024 * 1024 {
        return;
    }
    let mut raw = b"0 g\n".to_vec();
    for x in 0..256 {
        raw.extend_from_slice(format!("{x} 0 1 1 re f\n").as_bytes());
    }
    raw.extend_from_slice(data);
    raw.extend_from_slice(b"\n%");
    raw.resize(raw.len().max(256 * 1024), b' ');
    raw.push(b'\n');
    let mut doc = Document::with_version("1.5");
    let pages = doc.new_object_id();
    let content = doc.add_object(Stream::new(Dictionary::new(), raw));
    let page = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages, "Contents" => content,
        "MediaBox" => vec![0.into(),0.into(),256.into(),256.into()],
        "Resources" => Dictionary::new(),
    });
    doc.objects.insert(
        pages,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1,
        }),
    );
    let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    doc.trailer.set("Root", root);
    let _ = raster_rebuild::rebuild_banded_rasters(&mut doc);
});
