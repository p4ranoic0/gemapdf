//! La normalización léxica de números en content streams es sin pérdida:
//! cambia la escritura (`-68.000000` → `-68`), nunca el valor, y respeta
//! cadenas, diccionarios, imágenes inline y los streams compartidos de
//! `/Contents`.

use flate2::{write::ZlibEncoder, Compression};
use gema_compress::{compress, CompressOptions};
use lopdf::{dictionary, Document, Object, ObjectId, Stream};
use std::io::Write;

fn flate(raw: &[u8]) -> Vec<u8> {
    let mut e = ZlibEncoder::new(Vec::new(), Compression::fast());
    e.write_all(raw).unwrap();
    e.finish().unwrap()
}

fn flate_stream(raw: &[u8]) -> Stream {
    Stream::new(dictionary! { "Filter" => "FlateDecode" }, flate(raw))
}

/// Dos páginas con `/Contents [compartido cola_i]` y un Form XObject.
fn synthetic() -> Vec<u8> {
    let mut shared =
        String::from("q 0.50 0.000 0.0 rg\n(texto 1.0 \\( 0.50 \\) (anidado 2.0)) Tj\n");
    for i in 0..3000 {
        shared.push_str(&format!(
            "{i}.000000 -{}.250000 m {}.0 0.5 l S\n",
            (i * 37) % 600,
            (i * 91) % 700
        ));
    }
    shared.push_str("/Span << /MCID 1.0 /K [0.50] >> BDC EMC\n");
    let mut inline = b"BI /W 2 /H 1 /BPC 8 /CS /G ID ".to_vec();
    inline.extend_from_slice(b"1.0 0.50 \x00\xff(\n\nEI Q\n");
    let cms: String = (1..60)
        .map(|i| format!("1.0 0.0 0.0 1.0 {i}.0 {}.50 cm\n", i * 3))
        .collect();
    let tail1 = [cms.as_bytes(), &inline].concat();
    let tail2 = b"0.5 0.5 100.0 100.0 re f\n".to_vec();

    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let shared_id = doc.add_object(flate_stream(shared.as_bytes()));
    let t1 = doc.add_object(flate_stream(&tail1));
    let t2 = doc.add_object(flate_stream(&tail2));
    let mut form = flate_stream(b"0.50 w 1.0 2.0 m 3.0 4.0 l S");
    form.dict.set("Type", "XObject");
    form.dict.set("Subtype", "Form");
    form.dict
        .set("BBox", vec![0.into(), 0.into(), 100.into(), 100.into()]);
    let form_id = doc.add_object(form);
    let res = doc.add_object(dictionary! { "XObject" => dictionary! { "Fm0" => form_id } });
    let mut kids: Vec<Object> = vec![];
    for tail in [t1, t2] {
        let page = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages_id, "Resources" => res,
            "Contents" => vec![shared_id.into(), tail.into()],
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        });
        kids.push(page.into());
    }
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => 2 }),
    );
    let cat = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", cat);
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

fn decoded(doc: &Document, id: ObjectId) -> Vec<u8> {
    doc.get_object(id)
        .unwrap()
        .as_stream()
        .unwrap()
        .decompressed_content()
        .unwrap()
}

#[test]
fn numbers_normalized_everything_else_verbatim_and_shared_stream_intact() {
    let input = synthetic();
    let out = compress(&input, &CompressOptions::default())
        .unwrap()
        .output;
    let doc = Document::load_mem(&out).unwrap();
    let pages: Vec<ObjectId> = doc.get_pages().into_values().collect();
    assert_eq!(pages.len(), 2);

    let c1 = doc.get_page_contents(pages[0]);
    let c2 = doc.get_page_contents(pages[1]);
    // Los arrays NO se funden y el primer stream sigue compartido.
    assert_eq!((c1.len(), c2.len()), (2, 2));
    assert_eq!(c1[0], c2[0]);

    let shared = String::from_utf8(decoded(&doc, c1[0])).unwrap();
    assert!(shared.starts_with("q .5 0 0 rg\n(texto 1.0 \\( 0.50 \\) (anidado 2.0)) Tj\n"));
    assert!(shared.contains(&format!(
        "\n2999 -{}.25 m {} .5 l S\n",
        (2999 * 37) % 600,
        (2999 * 91) % 700
    )));
    assert!(shared.contains("/Span << /MCID 1.0 /K [0.50] >> BDC EMC\n"));

    let tail1 = decoded(&doc, c1[1]);
    let mut expect: Vec<u8> = (1..60)
        .flat_map(|i| format!("1 0 0 1 {i} {}.5 cm\n", i * 3).into_bytes())
        .collect();
    expect.extend_from_slice(b"BI /W 2 /H 1 /BPC 8 /CS /G ID ");
    expect.extend_from_slice(b"1.0 0.50 \x00\xff(\n\nEI Q\n");
    assert!(tail1 == expect, "cola 1 distinta");
    assert_eq!(decoded(&doc, c2[1]), b".5 .5 100 100 re f\n");

    let form = doc
        .objects
        .values()
        .filter_map(|o| o.as_stream().ok())
        .find(|s| s.dict.get(b"Subtype").and_then(|o| o.as_name()).ok() == Some(b"Form".as_slice()))
        .unwrap();
    assert_eq!(form.decompressed_content().unwrap(), b".5 w 1 2 m 3 4 l S");
}

#[test]
fn compress_is_idempotent_on_normalized_output() {
    let once = compress(&synthetic(), &CompressOptions::default())
        .unwrap()
        .output;
    let twice = compress(&once, &CompressOptions::default()).unwrap().output;
    let (a, b) = (
        Document::load_mem(&once).unwrap(),
        Document::load_mem(&twice).unwrap(),
    );
    let pa: Vec<_> = a.get_pages().into_values().collect();
    let pb: Vec<_> = b.get_pages().into_values().collect();
    for (x, y) in pa.iter().zip(&pb) {
        let ca: Vec<_> = a
            .get_page_contents(*x)
            .into_iter()
            .map(|i| decoded(&a, i))
            .collect();
        let cb: Vec<_> = b
            .get_page_contents(*y)
            .into_iter()
            .map(|i| decoded(&b, i))
            .collect();
        assert_eq!(ca, cb);
    }
}
