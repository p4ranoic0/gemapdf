#![no_main]
//! La normalización léxica de números en content streams: los bytes del fuzzer
//! son el content stream (Flate) de una página. `compress` no puede entrar en
//! pánico y su salida debe volver a abrirse.

use std::io::Write;

use flate2::write::ZlibEncoder;
use flate2::Compression;
use libfuzzer_sys::fuzz_target;
use lopdf::{dictionary, Document, Object, Stream};

fn pdf_with_content(content: &[u8]) -> Option<Vec<u8>> {
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::fast());
    enc.write_all(content).ok()?;
    let deflated = enc.finish().ok()?;
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let content_id = doc.add_object(Stream::new(
        dictionary! { "Filter" => "FlateDecode" },
        deflated,
    ));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages_id, "Contents" => content_id,
        "MediaBox" => vec![0.into(), 0.into(), 200.into(), 200.into()],
    });
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1,
        }),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    let mut out = Vec::new();
    doc.save_to(&mut out).ok()?;
    Some(out)
}

fuzz_target!(|data: &[u8]| {
    let Some(pdf) = pdf_with_content(data) else {
        return;
    };
    if let Ok(res) = gema_compress::compress(&pdf, &gema_compress::CompressOptions::default()) {
        assert!(Document::load_mem(&res.output).is_ok());
    }
});
