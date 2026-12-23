//! Lo que el reporte dice debe ser lo que pasó con el documento.
use gema_compress::{compress, CompressOptions, ImageAction, ReportJson, SignaturePolicy};
use lopdf::{
    dictionary, Document, EncryptionState, EncryptionVersion, Object, Permissions, Stream,
    StringFormat,
};

const XMP: &[u8] = b"<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">titulo sintetico titulo sintetico titulo sintetico</x:xmpmeta>";

/// Una página con texto repetitivo (`lines` líneas), `/Info` y XMP propios.
fn document(lines: usize) -> Document {
    let mut doc = Document::with_version("1.5");
    let pages = doc.new_object_id();
    let content = b"0 0 10 10 re f\n".repeat(lines);
    let content = doc.add_object(Stream::new(dictionary! {}, content));
    let page = dictionary! {
        "Type" => "Page", "Parent" => pages, "Contents" => content,
        "MediaBox" => vec![0.into(), 0.into(), 200.into(), 200.into()],
    };
    let page = doc.add_object(page);
    doc.objects.insert(
        pages,
        dictionary! { "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1 }.into(),
    );
    let xmp = doc.add_object(Stream::new(
        dictionary! { "Type" => "Metadata", "Subtype" => "XML" },
        XMP.to_vec(),
    ));
    let root =
        doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages, "Metadata" => xmp });
    let info = doc.add_object(dictionary! { "Title" => Object::string_literal("Sintetico") });
    doc.trailer.set("Root", root);
    doc.trailer.set("Info", info);
    doc
}

fn bytes(mut doc: Document) -> Vec<u8> {
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

fn kinds(report: &gema_compress::Report) -> Vec<&'static str> {
    let json = ReportJson::from_report(report, Some(SignaturePolicy::Ignore));
    json.warnings.iter().map(|w| w.kind).collect()
}

#[test]
fn removing_owner_password_protection_is_reported() {
    let mut doc = document(2000);
    let id = Object::String(vec![7; 16], StringFormat::Hexadecimal);
    doc.trailer.set("ID", vec![id.clone(), id]);
    let state = EncryptionState::try_from(EncryptionVersion::V2 {
        document: &doc,
        owner_password: "propietario",
        user_password: "",
        key_length: 128,
        permissions: Permissions::empty(),
    })
    .unwrap();
    doc.encrypt(&state).unwrap();
    let result = compress(&bytes(doc), &CompressOptions::default()).unwrap();
    // El comportamiento no cambia: sale sin cifrar. Ahora, además, se avisa.
    let output = Document::load_mem(&result.output).unwrap();
    assert!(!output.trailer.has(b"Encrypt") && !output.was_encrypted());
    assert!(kinds(&result.report).contains(&"encryption_removed"));

    let plain = bytes(document(2000));
    let result = compress(&plain, &CompressOptions::default()).unwrap();
    assert!(!kinds(&result.report).contains(&"encryption_removed"));
}

#[test]
fn direct_palettes_survive_owner_password_protection() {
    let palette = vec![1, 2, 3, 250, 251, 252];
    let mut doc = document(2000);
    let id = Object::String(vec![7; 16], StringFormat::Hexadecimal);
    doc.trailer.set("ID", vec![id.clone(), id]);
    let state = EncryptionState::try_from(EncryptionVersion::V2 {
        document: &doc,
        owner_password: "propietario",
        user_password: "",
        key_length: 128,
        permissions: Permissions::empty(),
    })
    .unwrap();
    // lopdf no cifra los diccionarios de los streams; un PDF conforme sí.
    let stream_id = *doc
        .objects
        .iter()
        .find(|(_, o)| o.as_stream().is_ok())
        .unwrap()
        .0;
    let mut value = Object::String(palette.clone(), StringFormat::Hexadecimal);
    lopdf::encryption::encrypt_object(&state, stream_id, &mut value).unwrap();
    let stream = doc.get_object_mut(stream_id).unwrap();
    stream.as_stream_mut().unwrap().dict.set("Paleta", value);
    doc.encrypt(&state).unwrap();

    let result = compress(&bytes(doc), &CompressOptions::default()).unwrap();
    let output = Document::load_mem(&result.output).unwrap();
    let kept = output
        .objects
        .values()
        .filter_map(|o| o.as_stream().ok()?.dict.get(b"Paleta").ok())
        .next()
        .unwrap();
    assert_eq!(kept.as_str().unwrap(), palette);
}

#[test]
fn metadata_is_kept_when_asked() {
    let input = bytes(document(2000));
    let opts = CompressOptions {
        remove_metadata: false,
        ..Default::default()
    };
    let output = Document::load_mem(&compress(&input, &opts).unwrap().output).unwrap();
    let info = output
        .trailer
        .get(b"Info")
        .and_then(|o| output.dereference(o));
    let title = info.unwrap().1.as_dict().unwrap().get(b"Title").unwrap();
    assert_eq!(title.as_str().unwrap(), b"Sintetico");
    let xmp = output.catalog().unwrap().get(b"Metadata").unwrap();
    let xmp = output.get_object(xmp.as_reference().unwrap()).unwrap();
    let xmp = xmp.as_stream().unwrap();
    // Los lectores XMP esperan texto plano, sin filtro.
    assert_eq!(xmp.content, XMP);
}

#[test]
fn a_returned_original_is_not_reported_as_modified() {
    // Firmado, diminuto y con una imagen que sí se recomprime: el ahorro no paga
    // la reescritura y se devuelve el original, con la firma intacta.
    let pixels: Vec<u8> = (0..400 * 400 * 3).map(|i| (i / 1200) as u8).collect();
    let mut jpeg = Vec::new();
    jpeg_encoder::Encoder::new(&mut jpeg, 60)
        .encode(&pixels, 400, 400, jpeg_encoder::ColorType::Rgb)
        .unwrap();
    let mut doc = document(1);
    let image = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Image", "Width" => 400, "Height" => 400,
            "BitsPerComponent" => 8, "ColorSpace" => "DeviceRGB", "Filter" => "DCTDecode",
        },
        jpeg,
    ));
    let page = doc.get_pages()[&1];
    let page = doc.get_dictionary_mut(page).unwrap();
    page.set("ByteRange", vec![0.into(), 1.into(), 2.into(), 3.into()]);
    page.set(
        "Resources",
        dictionary! { "XObject" => dictionary! { "Im" => image } },
    );
    doc.catalog_mut().unwrap().remove(b"Metadata");
    let mut input = Vec::new();
    doc.prune_objects();
    doc.save_modern(&mut input).unwrap();
    let result = compress(&input, &CompressOptions::default()).unwrap();
    assert!(result.output == input, "el caso exige el piso de tamaño");
    let json = ReportJson::from_report(&result.report, Some(SignaturePolicy::Ignore));
    assert!(json.document.is_signed);
    assert!(!json.document.document_modified);
    assert!(json.document.cryptographic_validity_preserved);
    assert!(json.document.visual_appearance_preserved);
    let image = &result.report.images[0];
    assert_eq!(image.action, ImageAction::Kept);
    assert_eq!(image.output_bytes, image.original_bytes);
    assert!(kinds(&result.report).contains(&"original_kept"));
}
