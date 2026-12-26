#![cfg(target_arch = "wasm32")]

use lopdf::{dictionary, Document, Object, Stream};
#[cfg(feature = "edit")]
use wasm_bindgen::JsCast;
use wasm_bindgen::JsValue;
use wasm_bindgen_test::*;

#[cfg(feature = "compress")]
fn minimal_pdf() -> Vec<u8> {
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let content_id = doc.add_object(Stream::new(dictionary! {}, Vec::new()));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "Contents" => content_id,
        "MediaBox" => vec![0.into(), 0.into(), 100.into(), 100.into()],
    });
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => vec![page_id.into()],
            "Count" => 1,
        }),
    );
    let catalog_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog_id);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).unwrap();
    bytes
}

#[wasm_bindgen_test]
#[cfg(feature = "compress")]
fn analyze_returns_a_plain_js_report() {
    let report = gema_wasm::analyze(&minimal_pdf()).unwrap();
    let input = js_sys::Reflect::get(&report, &"input".into()).unwrap();
    let pages = js_sys::Reflect::get(&input, &"pages".into()).unwrap();
    assert_eq!(pages.as_f64(), Some(1.0));
    let document = js_sys::Reflect::get(&report, &"document".into()).unwrap();
    let scanned = js_sys::Reflect::get(&document, &"has_scanned_pages".into()).unwrap();
    assert_eq!(scanned.as_bool(), Some(false));
}

#[wasm_bindgen_test]
#[cfg(feature = "compress")]
fn compress_returns_parseable_pdf_bytes() {
    let output = gema_wasm::compress(&minimal_pdf(), "ebook").unwrap();
    assert!(Document::load_mem(&output).is_ok());
}

#[wasm_bindgen_test]
#[cfg(feature = "compress")]
fn unknown_profile_is_a_js_error() {
    assert!(gema_wasm::compress(&minimal_pdf(), "unknown").is_err());
}

#[wasm_bindgen_test]
#[cfg(feature = "compress")]
fn compress_with_report_accepts_memory_limits() {
    let options = js_sys::Object::new();
    js_sys::Reflect::set(
        &options,
        &"max_memory_bytes".into(),
        &JsValue::from_f64(64.0 * 1024.0 * 1024.0),
    )
    .unwrap();
    js_sys::Reflect::set(
        &options,
        &"max_parallel_images".into(),
        &JsValue::from_f64(1.0),
    )
    .unwrap();
    js_sys::Reflect::set(
        &options,
        &"max_image_bytes".into(),
        &JsValue::from_f64(32.0 * 1024.0 * 1024.0),
    )
    .unwrap();
    js_sys::Reflect::set(&options, &"dedupe_images".into(), &JsValue::TRUE).unwrap();

    let result =
        gema_wasm::compress_with_report(&minimal_pdf(), "ebook", options.into(), None).unwrap();
    let output = js_sys::Reflect::get(&result, &"output".into()).unwrap();
    let bytes = js_sys::Uint8Array::new(&output).to_vec();
    assert!(Document::load_mem(&bytes).is_ok());
    let report = js_sys::Reflect::get(&result, &"report".into()).unwrap();
    let images = js_sys::Reflect::get(&report, &"images".into()).unwrap();
    let deduplicated = js_sys::Reflect::get(&images, &"deduplicated".into()).unwrap();
    assert_eq!(deduplicated.as_f64(), Some(0.0));
}

#[cfg(feature = "edit")]
fn pdf_with_text(content: &[u8]) -> Vec<u8> {
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    });
    let content_id = doc.add_object(Stream::new(dictionary! {}, content.to_vec()));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "Contents" => content_id,
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
    });
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => vec![page_id.into()],
            "Count" => 1,
        }),
    );
    let catalog_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog_id);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).unwrap();
    bytes
}

/// El contrato que consume el editor: regiones como objetos JS planos, salida
/// `Uint8Array` y estados en snake_case con el `id` devuelto tal cual.
#[wasm_bindgen_test]
#[cfg(feature = "edit")]
fn remove_text_glyphs_speaks_plain_js() {
    let input = pdf_with_text(b"BT /F1 12 Tf 1 0 0 1 100 700 Tm (Secreto) Tj ET");
    let region = js_sys::Object::new();
    for (key, value) in [
        ("page", 0.0),
        ("x", 90.0),
        ("y", 690.0),
        ("width", 200.0),
        ("height", 30.0),
    ] {
        js_sys::Reflect::set(&region, &key.into(), &JsValue::from_f64(value)).unwrap();
    }
    js_sys::Reflect::set(&region, &"id".into(), &"bloque-7".into()).unwrap();
    let regions = js_sys::Array::of1(&region);

    let result = gema_wasm::remove_text_glyphs(&input, regions.into()).unwrap();
    let output = js_sys::Reflect::get(&result, &"output".into()).unwrap();
    let bytes = js_sys::Uint8Array::new(&output).to_vec();
    let doc = Document::load_mem(&bytes).unwrap();
    let page_id = doc.get_pages()[&1];
    let content = doc.get_page_content(page_id).unwrap();
    assert!(!content.windows(7).any(|window| window == b"Secreto"));

    let report = js_sys::Reflect::get(&result, &"report".into()).unwrap();
    let reported = js_sys::Reflect::get(&report, &"regions".into()).unwrap();
    let first = js_sys::Array::from(&reported).get(0);
    let field = |name: &str| js_sys::Reflect::get(&first, &name.into()).unwrap();
    assert_eq!(field("id").as_string().as_deref(), Some("bloque-7"));
    assert_eq!(field("status").as_string().as_deref(), Some("removed"));
    assert_eq!(field("removed_glyphs").as_f64(), Some(7.0));
    let report_field = |name: &str| js_sys::Reflect::get(&report, &name.into()).unwrap();
    assert_eq!(report_field("schema_version").as_f64(), Some(1.0));
    assert_eq!(report_field("modified").as_bool(), Some(true));
    assert_eq!(report_field("inspection_incomplete").as_bool(), Some(false));
    assert!(js_sys::Array::is_array(&report_field("not_inspected")));
    assert!(js_sys::Array::is_array(&report_field("residual_risks")));
    assert_eq!(report_field("signature").is_object(), true);
}

#[wasm_bindgen_test]
#[cfg(feature = "edit")]
fn remove_text_glyphs_rejects_malformed_regions() {
    let input = pdf_with_text(b"BT /F1 12 Tf 1 0 0 1 100 700 Tm (Hola) Tj ET");
    assert!(gema_wasm::remove_text_glyphs(&input, JsValue::from_str("no es un array")).is_err());
}

#[cfg(feature = "edit")]
fn two_pages() -> Vec<u8> {
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let kids: Vec<Object> = [
        b"BT /F1 12 Tf 10 10 Td (UNO) Tj ET".to_vec(),
        b"BT /F1 12 Tf 10 10 Td (DOS) Tj ET".to_vec(),
    ]
    .into_iter()
    .map(|ops| {
        let content = doc.add_object(Stream::new(dictionary! {}, ops));
        doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages_id, "Contents" => content,
            "MediaBox" => vec![0.into(), 0.into(), 100.into(), 100.into()],
        })
        .into()
    })
    .collect();
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => 2 }),
    );
    let catalog_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog_id);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).unwrap();
    bytes
}

#[wasm_bindgen_test]
#[cfg(feature = "edit")]
fn arrange_pages_speaks_plain_js() {
    let spec = |source: f64, rotate: Option<&str>| {
        let o = js_sys::Object::new();
        js_sys::Reflect::set(&o, &"source".into(), &JsValue::from_f64(source)).unwrap();
        if let Some(r) = rotate {
            js_sys::Reflect::set(&o, &"rotate".into(), &r.into()).unwrap();
        }
        o
    };
    let plan = js_sys::Array::of2(&spec(1.0, Some("r90")), &spec(0.0, None));
    let result = gema_wasm::arrange_pages(&two_pages(), plan.into()).unwrap();
    let output = js_sys::Reflect::get(&result, &"output".into()).unwrap();
    let doc = Document::load_mem(&js_sys::Uint8Array::new(&output).to_vec()).unwrap();
    let pages = doc.get_pages();
    let first = doc.get_page_content(pages[&1]).unwrap();
    assert!(first.windows(3).any(|w| w == b"DOS"));
    let rotate = doc
        .get_dictionary(pages[&1])
        .unwrap()
        .get(b"Rotate")
        .unwrap()
        .as_i64()
        .unwrap();
    assert_eq!(rotate, 90);
    let report = js_sys::Reflect::get(&result, &"report".into()).unwrap();
    let field = |name: &str| js_sys::Reflect::get(&report, &name.into()).unwrap();
    assert_eq!(field("pages_out").as_f64(), Some(2.0));
    assert_eq!(field("page_labels").as_string().as_deref(), Some("absent"));
    assert!(js_sys::Array::is_array(&field("dropped")));
}

#[wasm_bindgen_test]
#[cfg(feature = "edit")]
fn arrange_pages_rejects_bad_plans() {
    assert!(gema_wasm::arrange_pages(&two_pages(), JsValue::from_str("no")).is_err());
    let dup = js_sys::Array::new();
    for _ in 0..2 {
        let o = js_sys::Object::new();
        js_sys::Reflect::set(&o, &"source".into(), &JsValue::from_f64(0.0)).unwrap();
        dup.push(&o);
    }
    assert!(gema_wasm::arrange_pages(&two_pages(), dup.into()).is_err());
}

#[wasm_bindgen_test]
#[cfg(feature = "edit")]
fn redact_text_regions_speaks_plain_js() {
    let input = pdf_with_text(b"BT /F1 12 Tf 100 700 Td (Secreto) Tj 100 0 Td (Publico) Tj ET");
    let regions =
        js_sys::JSON::parse(r#"[{"id":"r","page":0,"x":95,"y":695,"width":50,"height":20}]"#)
            .unwrap();
    let result = gema_wasm::redact_text_regions(&input, regions).unwrap();
    assert!(!result.is_instance_of::<js_sys::Map>());
    let output = js_sys::Reflect::get(&result, &"output".into()).unwrap();
    assert!(output.is_instance_of::<js_sys::Uint8Array>());
    let doc = Document::load_mem(&js_sys::Uint8Array::new(&output).to_vec()).unwrap();
    let text = doc.extract_text(&[1]).unwrap();
    assert!(!text.contains("Secreto"));
    assert!(text.contains("Publico"));
    let pages = js_sys::Reflect::get(&result, &"pages".into()).unwrap();
    assert!(js_sys::Array::is_array(&pages));
    let pages = js_sys::Array::from(&pages);
    assert_eq!(pages.length(), 1);
    let first = pages.get(0);
    assert!(!first.is_instance_of::<js_sys::Map>());
    assert_eq!(
        js_sys::Reflect::get(&first, &"page".into())
            .unwrap()
            .as_f64(),
        Some(0.)
    );
    assert_eq!(
        js_sys::Reflect::get(&first, &"status".into())
            .unwrap()
            .as_string()
            .as_deref(),
        Some("redacted")
    );
    let reasons = js_sys::Reflect::get(&first, &"reasons".into()).unwrap();
    assert!(js_sys::Array::is_array(&reasons));
    assert_eq!(js_sys::Array::from(&reasons).length(), 0);

    let unsafe_input = pdf_with_text(b"95 695 50 20 re f");
    let regions =
        js_sys::JSON::parse(r#"[{"id":"r","page":0,"x":95,"y":695,"width":50,"height":20}]"#)
            .unwrap();
    let result = gema_wasm::redact_text_regions(&unsafe_input, regions).unwrap();
    let pages = js_sys::Reflect::get(&result, &"pages".into()).unwrap();
    let first = js_sys::Array::from(&pages).get(0);
    assert_eq!(
        js_sys::Reflect::get(&first, &"status".into())
            .unwrap()
            .as_string()
            .as_deref(),
        Some("needs_raster")
    );
    let reasons = js_sys::Reflect::get(&first, &"reasons".into()).unwrap();
    assert!(js_sys::Array::from(&reasons).includes(&"path_in_region".into(), 0));
    assert!(gema_wasm::redact_text_regions(&input, JsValue::from_str("inválido")).is_err());
}

#[cfg(feature = "edit")]
#[wasm_bindgen_test]
fn decrypt_returns_plain_documents_untouched_and_rejects_garbage() {
    let input = two_pages();
    assert_eq!(gema_wasm::decrypt(&input, "x").ok().unwrap(), input);
    assert!(gema_wasm::decrypt(b"no es un pdf", "x").is_err());
}

#[cfg(feature = "edit")]
#[wasm_bindgen_test]
fn encrypt_round_trips_with_fresh_randomness() {
    let input = two_pages();
    let first = gema_wasm::encrypt(&input, "clave ñ").ok().unwrap();
    let second = gema_wasm::encrypt(&input, "clave ñ").ok().unwrap();
    assert_ne!(first, second);
    assert!(gema_wasm::decrypt(&first, "otra").is_err());
    assert!(gema_wasm::decrypt(&first, "clave ñ").is_ok());
    assert!(gema_wasm::encrypt(&first, "clave").is_err());
    assert!(gema_wasm::encrypt(&input, "").is_err());
}
