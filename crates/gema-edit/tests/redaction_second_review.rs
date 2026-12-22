use gema_edit::{redact_text_regions, PageRedactionStatus, TextRegion};
use lopdf::{dictionary, Dictionary, Document, Object, Stream, StringFormat};
#[path = "../src/test_support.rs"]
mod support;
use support::Fixture;

const SECRET: &str = "ULTRASECRETO_Ñ_42";
fn region(page: u32) -> TextRegion {
    TextRegion {
        id: "second".into(),
        page,
        x: 95.,
        y: 695.,
        width: 65.,
        height: 20.,
    }
}
fn encoded_secret(utf16: bool) -> Vec<u8> {
    if utf16 {
        [
            vec![0xfe, 0xff],
            SECRET.encode_utf16().flat_map(u16::to_be_bytes).collect(),
        ]
        .concat()
    } else {
        SECRET.as_bytes().to_vec()
    }
}
fn secret_string(utf16: bool) -> Object {
    Object::String(encoded_secret(utf16), StringFormat::Hexadecimal)
}
fn assert_no_secret(pdf: &[u8]) {
    fn bytes(bytes: &[u8]) {
        for needle in [
            SECRET.as_bytes().to_vec(),
            encoded_secret(true)[2..].to_vec(),
        ] {
            assert!(
                !bytes.windows(needle.len()).any(|w| w == needle),
                "secreto recuperable"
            );
        }
    }
    fn object(value: &Object) {
        match value {
            Object::String(value, _) => bytes(value),
            Object::Array(items) => items.iter().for_each(object),
            Object::Dictionary(dict) => dict.iter().for_each(|(_, value)| object(value)),
            Object::Stream(stream) => {
                stream.dict.iter().for_each(|(_, value)| object(value));
                bytes(&stream.get_plain_content().unwrap());
            }
            _ => {}
        }
    }
    let doc = Document::load_mem(pdf).unwrap();
    doc.objects.values().for_each(object);
    doc.trailer.iter().for_each(|(_, value)| object(value));
}
fn surface(f: &mut Fixture, page: lopdf::ObjectId, key: &str, utf16: bool) {
    match key {
        "Info" => {
            let value = f.doc.add_object(secret_string(utf16));
            let info = f.doc.add_object(dictionary! { "Title" => value });
            f.doc.trailer.set("Info", info);
        }
        "CatalogMetadata" | "Metadata" => {
            let mut stream = Stream::new(
                dictionary! { "Type" => "Metadata", "Subtype" => "XML" },
                encoded_secret(utf16),
            );
            stream.compress().unwrap();
            let id = f.doc.add_object(stream);
            if key == "CatalogMetadata" {
                f.set_catalog("Metadata", id);
            } else {
                f.doc.get_dictionary_mut(page).unwrap().set("Metadata", id);
            }
        }
        "PieceInfo" => {
            let private = f
                .doc
                .add_object(Stream::new(dictionary! {}, encoded_secret(utf16)));
            let data = f
                .doc
                .add_object(dictionary! { "Editor" => dictionary! { "Private" => private } });
            f.doc.get_dictionary_mut(page).unwrap().set(key, data);
        }
        "Thumb" => {
            let thumbnail = f.doc.add_object(Stream::new(dictionary! { "Subtype" => "Image", "Width" => 1, "Height" => 1, "BitsPerComponent" => 8, "ColorSpace" => "DeviceGray", "Secret" => secret_string(utf16) }, vec![0]));
            f.doc.get_dictionary_mut(page).unwrap().set(key, thumbnail);
        }
        key => {
            let value = f.doc.add_object(secret_string(utf16));
            let mut elem =
                dictionary! { "Type" => "StructElem", "S" => "P", "Pg" => page, "K" => 0 };
            elem.set(key, value);
            let id = f.doc.add_object(elem);
            f.set_catalog("StructTreeRoot", dictionary! { "K" => vec![id.into()] });
        }
    }
}
fn sanitizes(key: &str) {
    for utf16 in [false, true] {
        let mut f = Fixture::new();
        let page = f.text_page(b"BT /F1 12 Tf 100 700 Td (Secreto) Tj ET");
        surface(&mut f, page, key, utf16);
        let result = redact_text_regions(&f.bytes(), &[region(0)]).unwrap();
        assert_eq!(
            result.pages[0].status,
            PageRedactionStatus::Redacted,
            "{key}: {:?}",
            result.pages
        );
        assert_no_secret(&result.output);
        let doc = Document::load_mem(&result.output).unwrap();
        assert!(!doc.trailer.has(b"Info"));
        if matches!(key, "ActualText" | "Alt" | "E" | "T") {
            assert!(doc.catalog().unwrap().has(b"StructTreeRoot"));
        }
    }
}
#[test]
fn round_b_sanitizes_info() {
    sanitizes("Info");
}
#[test]
fn round_b_sanitizes_catalog_metadata() {
    sanitizes("CatalogMetadata");
}
#[test]
fn round_b_sanitizes_page_metadata() {
    sanitizes("Metadata");
}
#[test]
fn round_b_sanitizes_piece_info() {
    sanitizes("PieceInfo");
}
#[test]
fn round_b_sanitizes_thumbnail() {
    sanitizes("Thumb");
}
#[test]
fn round_b_sanitizes_struct_actual_text() {
    sanitizes("ActualText");
}
#[test]
fn round_b_sanitizes_struct_alt() {
    sanitizes("Alt");
}
#[test]
fn round_b_sanitizes_struct_expansion() {
    sanitizes("E");
}
#[test]
fn round_b_sanitizes_struct_title() {
    sanitizes("T");
}

#[test]
fn round_b_mixed_pages_sanitize_only_redacted_and_ambiguous_structure() {
    let mut f = Fixture::new();
    let accepted = f.text_page(b"BT /F1 12 Tf 100 700 Td (Secreto) Tj ET");
    let rejected = f.text_page(b"BT /F1 12 Tf 100 700 Td (Publico) Tj ET 95 695 65 20 re f");
    for key in ["Metadata", "PieceInfo", "Thumb"] {
        surface(&mut f, accepted, key, false);
        f.doc.get_dictionary_mut(rejected).unwrap().set(
            key,
            dictionary! { "Keep" => Object::string_literal("OTHER_PAGE") },
        );
    }
    let other = f.doc.add_object(dictionary! { "Type" => "StructElem", "S" => "P", "Pg" => rejected, "Alt" => Object::string_literal("OTHER_PAGE") });
    // Nodo directo, asociación ambigua aunque sus hijos pertenezcan a otra página.
    f.set_catalog("StructTreeRoot", dictionary! { "K" => dictionary! { "Type" => "StructElem", "Alt" => secret_string(true), "K" => other } });
    surface(&mut f, accepted, "Info", false);
    let input = f.bytes();
    let result = redact_text_regions(&input, &[region(0), region(1)]).unwrap();
    assert_eq!(
        result.pages[0].status,
        PageRedactionStatus::Redacted,
        "{:?}",
        result.pages
    );
    assert_eq!(result.pages[1].status, PageRedactionStatus::NeedsRaster);
    let doc = Document::load_mem(&result.output).unwrap();
    assert_no_secret(&result.output);
    for key in [b"Metadata".as_slice(), b"PieceInfo", b"Thumb"] {
        assert!(!doc.get_dictionary(accepted).unwrap().has(key));
        assert!(doc.get_dictionary(rejected).unwrap().has(key));
    }
    assert_eq!(
        doc.get_page_content(rejected).unwrap(),
        f.doc.get_page_content(rejected).unwrap()
    );
    assert!(doc.get_dictionary(other).unwrap().has(b"Alt"));
}

#[test]
fn round_b_no_redacted_page_is_byte_identical() {
    let mut f = Fixture::new();
    let p = f.text_page(b"95 695 65 20 re f");
    surface(&mut f, p, "Info", true);
    surface(&mut f, p, "CatalogMetadata", true);
    let input = f.bytes();
    let result = redact_text_regions(&input, &[region(0)]).unwrap();
    assert_eq!(result.pages[0].status, PageRedactionStatus::NeedsRaster);
    assert_eq!(result.output, input);
}

#[test]
fn round_b_illegible_and_cyclic_metadata_still_fail_closed() {
    for malformed in [false, true] {
        let mut f = Fixture::new();
        let p = f.text_page(b"BT /F1 12 Tf 100 700 Td (Secreto) Tj ET");
        let id = f.doc.new_object_id();
        f.doc.objects.insert(
            id,
            if malformed {
                Object::Integer(42)
            } else {
                Object::Reference(id)
            },
        );
        f.doc.get_dictionary_mut(p).unwrap().set("Metadata", id);
        let input = f.bytes();
        let result = redact_text_regions(&input, &[region(0)]).unwrap();
        assert_eq!(result.pages[0].status, PageRedactionStatus::NeedsRaster);
        assert_eq!(result.output, input);
    }
}

fn bad_font(descriptor: Dictionary) -> Vec<u8> {
    let mut f = Fixture::new();
    let p = f.text_page(b"BT /F1 10 Tf 1 0 0 1 100 100 Tm (A) Tj ET");
    f.doc.get_dictionary_mut(p).unwrap().set("Resources", dictionary! { "Font" => dictionary! { "F1" => dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "CustomFont", "FirstChar" => 65, "Widths" => vec![600.into()], "FontDescriptor" => descriptor,
    } } });
    f.bytes()
}
fn rejects_bad_metrics(descriptor: Dictionary) {
    let input = bad_font(descriptor);
    let r = TextRegion {
        x: 100.,
        y: 104.,
        width: 6.,
        height: 3.,
        ..region(0)
    };
    let result = redact_text_regions(&input, &[r]).unwrap();
    assert_eq!(
        result.pages[0].status,
        PageRedactionStatus::NeedsRaster,
        "{:?}",
        result.pages
    );
    assert_eq!(result.output, input);
}
#[test]
fn round_c_zero_ascent_keeps_a_minimum_ink_envelope() {
    rejects_bad_metrics(dictionary! { "Ascent" => 0, "Descent" => -200 });
}
#[test]
fn round_c_zero_font_bbox_keeps_a_minimum_ink_envelope() {
    rejects_bad_metrics(dictionary! { "FontBBox" => vec![0.into(),0.into(),0.into(),0.into()] });
}

#[test]
fn round_c_blank_space_is_not_ink_but_differences_can_paint_code_32() {
    for paints in [false, true] {
        let mut f = Fixture::new();
        let p = f.text_page(b"BT /F1 10 Tf 100 100 Td ( ) Tj ET");
        let encoding = if paints {
            Object::Dictionary(
                dictionary! { "BaseEncoding" => "MacRomanEncoding", "Differences" => vec![32.into(), Object::Name(b"A".to_vec())] },
            )
        } else {
            Object::Name(b"MacRomanEncoding".to_vec())
        };
        f.doc.get_dictionary_mut(p).unwrap().set("Resources", dictionary! { "Font" => dictionary! { "F1" => dictionary! {
            "Type" => "Font", "Subtype" => "TrueType", "BaseFont" => "Custom", "FirstChar" => 32, "Widths" => vec![600.into()], "Encoding" => encoding,
            "FontDescriptor" => dictionary! { "Flags" => 32, "Ascent" => 750, "Descent" => -200 },
        } } });
        let result = redact_text_regions(
            &f.bytes(),
            &[TextRegion {
                x: 100.,
                y: 104.,
                width: 6.,
                height: 3.,
                ..region(0)
            }],
        )
        .unwrap();
        assert_eq!(
            result.pages[0].status,
            if paints {
                PageRedactionStatus::NeedsRaster
            } else {
                PageRedactionStatus::Redacted
            }
        );
    }
}

#[test]
fn round_b_structure_indexes_cannot_retain_alternative_text() {
    let mut f = Fixture::new();
    let page = f.text_page(b"BT /F1 12 Tf 100 700 Td (Secreto) Tj ET");
    let e = f.doc.add_object(
        dictionary! { "Type" => "StructElem", "Pg" => page, "Alt" => secret_string(true) },
    );
    let parent_tree = f
        .doc
        .add_object(dictionary! { "Nums" => vec![0.into(), Object::Array(vec![e.into()])] });
    f.set_catalog("StructTreeRoot", dictionary! { "K" => Vec::<Object>::new(), "ParentTree" => parent_tree, "IDTree" => dictionary! { "Names" => vec![Object::string_literal("elementId"), e.into()] } });
    let result = redact_text_regions(&f.bytes(), &[region(0)]).unwrap();
    assert_eq!(result.pages[0].status, PageRedactionStatus::Redacted);
    assert_no_secret(&result.output);
    let doc = Document::load_mem(&result.output).unwrap();
    assert!(doc.get_dictionary(parent_tree).unwrap().has(b"Nums"));
}

#[test]
fn round_c_symbolic_code_32_is_not_assumed_blank() {
    let mut f = Fixture::new();
    let p = f.text_page(b"BT /F1 10 Tf 100 100 Td ( ) Tj ET");
    f.doc.get_dictionary_mut(p).unwrap().set("Resources", dictionary! { "Font" => dictionary! { "F1" => dictionary! {
        "Type" => "Font", "Subtype" => "TrueType", "BaseFont" => "SymbolicCustom", "FirstChar" => 32, "Widths" => vec![600.into()], "Encoding" => "MacRomanEncoding",
        "FontDescriptor" => dictionary! { "Flags" => 4, "Ascent" => 750, "Descent" => -200 },
    } } });
    let result = redact_text_regions(
        &f.bytes(),
        &[TextRegion {
            x: 100.,
            y: 104.,
            width: 6.,
            height: 3.,
            ..region(0)
        }],
    )
    .unwrap();
    assert_eq!(result.pages[0].status, PageRedactionStatus::NeedsRaster);
}
