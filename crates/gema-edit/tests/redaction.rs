use gema_edit::{
    redact_text_regions, redact_text_regions_with, EditOptions, PageRedactionStatus, TextRegion,
};
use lopdf::{content::Content, dictionary, Document, Object, Stream};

#[path = "../src/test_support.rs"]
mod support;
use support::Fixture;

const TEXT: &[u8] = b"BT /F1 12 Tf 100 700 Td (Secreto) Tj 100 0 Td (Publico) Tj ET";
fn region(page: u32) -> TextRegion {
    TextRegion {
        id: "r".into(),
        page,
        x: 95.,
        y: 695.,
        width: 50.,
        height: 20.,
    }
}
fn assert_rejected(input: &[u8], reason: &str) {
    let result = redact_text_regions(input, &[region(0)]).unwrap();
    assert_eq!(
        result.pages[0].status,
        PageRedactionStatus::NeedsRaster,
        "{:?}",
        result.pages
    );
    assert!(
        result.pages[0].reasons.iter().any(|r| r == reason),
        "{:?}",
        result.pages
    );
    assert_eq!(result.output, input);
}
fn append(f: &mut Fixture, page: lopdf::ObjectId, extra: &[u8]) {
    let id = f.doc.get_page_contents(page)[0];
    let stream = f.doc.get_object_mut(id).unwrap().as_stream_mut().unwrap();
    let mut content = stream.content.clone();
    content.extend_from_slice(extra);
    stream.set_content(content);
}
fn xobject(f: &mut Fixture, page: lopdf::ObjectId, subtype: &str) {
    let mut dict = dictionary! { "Type" => "XObject", "Subtype" => subtype };
    if subtype == "Image" {
        dict.set("Width", 1);
        dict.set("Height", 1);
        dict.set("BitsPerComponent", 8);
        dict.set("ColorSpace", "DeviceGray");
    } else {
        dict.set("BBox", vec![0.into(), 0.into(), 1.into(), 1.into()]);
    }
    let image = f.doc.add_object(Stream::new(dict, vec![0]));
    f.doc
        .get_dictionary_mut(page)
        .unwrap()
        .get_mut(b"Resources")
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set("XObject", dictionary! { "Im" => image });
}

#[test]
fn pure_text_is_removed_and_black_rectangles_are_added() {
    let mut f = Fixture::new();
    let page = f.text_page(TEXT);
    // La CTM final no debe afectar el recuadro; tampoco el path pendiente.
    append(&mut f, page, b" 2 0 0 2 5 8 cm 0 0 4 4 re");
    let input = f.bytes();
    let result = redact_text_regions(&input, &[region(0)]).unwrap();
    assert_eq!(
        result.pages[0].status,
        PageRedactionStatus::Redacted,
        "{:?}",
        result.pages
    );
    assert!(result.pages[0].reasons.is_empty());
    let out = Document::load_mem(&result.output).unwrap();
    let text = out.extract_text(&[1]).unwrap();
    assert!(!text.contains("Secreto"), "{text}");
    assert!(text.contains("Publico"), "{text}");
    let content = out.get_page_content(page).unwrap();
    assert!(content
        .windows(b"q 0 g 95 695 50 20 re f Q".len())
        .any(|w| w == b"q 0 g 95 695 50 20 re f Q"));
    let ops = Content::decode(&content).unwrap().operations;
    assert_eq!(ops[0].operator, "q");
    assert_eq!(ops[ops.len() - 7].operator, "Q");
    assert!(!result.output.windows(7).any(|w| w == b"Secreto"));
}

#[test]
fn images_and_forms_are_rejected() {
    for (subtype, extra, reason) in [
        (
            "Image",
            b" q 50 0 0 20 95 695 cm /Im Do Q".as_slice(),
            "image_in_region",
        ),
        ("Form", b" /Im Do", "form_xobject"),
    ] {
        let mut f = Fixture::new();
        let page = f.text_page(TEXT);
        xobject(&mut f, page, subtype);
        append(&mut f, page, extra);
        assert_rejected(&f.bytes(), reason);
    }
}

#[test]
fn paths_use_ctm_stack_curves_stroke_width_and_one_point_margin() {
    for extra in [
        " 95 695 50 20 re f",
        " 95 700 m 145 700 l S",
        " 95 700 m 105 720 130 680 145 700 c S",
        " q 2 0 0 2 95 695 cm 0 0 25 10 re f Q",
        " 94.5 700 m 94.5 710 l S",
        " 30 w 80 700 m 80 710 l S",
        " 95 695 50 20 re W n 95 700 m 145 700 l S",
        " 95 700 m q 1 0 0 1 300 0 cm 0 700 l Q S",
    ] {
        let mut f = Fixture::new();
        let page = f.text_page(TEXT);
        append(&mut f, page, extra.as_bytes());
        assert_rejected(&f.bytes(), "path_in_region");
    }
    for extra in [
        " 10 10 m 400 10 l S",
        " q 1 0 0 1 500 0 cm 0 0 10 10 re f Q",
        " 90 690 70 40 re n",
    ] {
        let mut f = Fixture::new();
        let page = f.text_page(TEXT);
        append(&mut f, page, extra.as_bytes());
        let result = redact_text_regions(&f.bytes(), &[region(0)]).unwrap();
        assert_eq!(
            result.pages[0].status,
            PageRedactionStatus::Redacted,
            "{extra}: {:?}",
            result.pages
        );
    }
}

#[test]
fn inline_images_shading_and_unknown_graphics_are_rejected() {
    for (extra, reason) in [
        (
            b" q 50 0 0 20 95 695 cm BI /W 1 /H 1 /BPC 8 /CS /G ID \0 EI Q".as_slice(),
            "inline_image",
        ),
        (b" /Sh sh", "shading"),
        (b" /GS gs", "inspection_incomplete"),
        (b" 1 2 mystery", "inspection_incomplete"),
        (b" /Pattern cs", "inspection_incomplete"),
        (b" /Span BMC", "inspection_incomplete"),
        (b" EMC", "inspection_incomplete"),
        (b" q", "inspection_incomplete"),
        (b" Q", "inspection_incomplete"),
        (b" 1", "inspection_incomplete"),
    ] {
        let mut f = Fixture::new();
        let page = f.text_page(TEXT);
        append(&mut f, page, extra);
        assert_rejected(&f.bytes(), reason);
    }
}

#[test]
fn annotations_include_one_point_margin_and_malformed_rectangles() {
    for rect in [
        Some(vec![94.into(), 700.into(), 94.5.into(), 710.into()]),
        None,
    ] {
        let mut f = Fixture::new();
        let page = f.text_page(TEXT);
        let mut annotation = dictionary! { "Subtype" => "Text" };
        if let Some(rect) = rect {
            annotation.set("Rect", rect);
        }
        let annot = f.doc.add_object(annotation);
        f.doc
            .get_dictionary_mut(page)
            .unwrap()
            .set("Annots", vec![Object::Reference(annot)]);
        assert_rejected(&f.bytes(), "annotation_in_region");
    }
}

#[test]
fn type3_and_page_geometry_are_rejected() {
    let mut f = Fixture::new();
    let page = f.text_page(TEXT);
    f.doc
        .get_dictionary_mut(page)
        .unwrap()
        .get_mut(b"Resources")
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set(
            "Font",
            dictionary! { "F1" => dictionary! { "Type" => "Font", "Subtype" => "Type3" } },
        );
    assert_rejected(&f.bytes(), "type3_font");
    let mut f = Fixture::new();
    let page = f.text_page(TEXT);
    f.doc.get_dictionary_mut(page).unwrap().set("UserUnit", 2);
    assert_rejected(&f.bytes(), "page_geometry");
}

#[test]
fn shared_streams_are_rejected_even_when_both_pages_are_requested() {
    let mut f = Fixture::new();
    let stream = f.content_stream(dictionary! {}, TEXT);
    for _ in 0..2 {
        f.add_page(stream, Some(Fixture::default_resources()), vec![]);
    }
    let input = f.bytes();
    for regions in [vec![region(0)], vec![region(0), region(1)]] {
        let result = redact_text_regions(&input, &regions).unwrap();
        assert_eq!(result.output, input);
        for p in result.pages {
            assert_eq!(p.status, PageRedactionStatus::NeedsRaster);
            assert!(p
                .reasons
                .contains(&"residual_risk:shared_content_stream".into()));
        }
    }
}

#[test]
fn retains_streams_referenced_outside_the_page() {
    let mut f = Fixture::new();
    let page = f.text_page(TEXT);
    let stream = f.doc.get_page_contents(page)[0];
    f.set_catalog("SecretCopy", stream);
    assert_rejected(&f.bytes(), "residual_risk:shared_content_stream");
}

#[test]
fn mixed_pages_and_unrequested_pages_keep_original_objects() {
    let mut f = Fixture::new();
    f.text_page(TEXT);
    let rejected = f.text_page(TEXT);
    xobject(&mut f, rejected, "Image");
    append(&mut f, rejected, b" q 50 0 0 20 95 695 cm /Im Do Q");
    let untouched = f.text_page(TEXT);
    let input = f.bytes();
    let result = redact_text_regions(&input, &[region(0), region(1)]).unwrap();
    assert_eq!(
        result.pages.iter().map(|p| p.status).collect::<Vec<_>>(),
        vec![
            PageRedactionStatus::Redacted,
            PageRedactionStatus::NeedsRaster
        ]
    );
    let out = Document::load_mem(&result.output).unwrap();
    for id in [rejected, untouched] {
        assert_eq!(out.objects[&id], f.doc.objects[&id]);
        for stream in f.doc.get_page_contents(id) {
            let before = f.doc.get_object(stream).unwrap().as_stream().unwrap();
            let after = out.get_object(stream).unwrap().as_stream().unwrap();
            assert_eq!(before.content, after.content);
            assert_eq!(before.dict, after.dict);
        }
    }
}

#[test]
fn page_is_atomic_and_limits_and_invalid_regions_are_respected() {
    let mut f = Fixture::new();
    let page = f.text_page(TEXT);
    append(&mut f, page, b" 200 695 50 20 re f");
    let input = f.bytes();
    let mut second = region(0);
    second.x = 200.;
    let result = redact_text_regions(&input, &[region(0), second]).unwrap();
    assert_eq!(result.output, input);
    let result = redact_text_regions(&input, &[]).unwrap();
    assert_eq!(result.output, input);
    assert!(result.pages.is_empty());
    let mut invalid = region(0);
    invalid.width = f64::NAN;
    let result = redact_text_regions(&input, &[invalid, region(u32::MAX)]).unwrap();
    assert_eq!(result.output, input);
    assert!(result
        .pages
        .iter()
        .all(|p| p.status == PageRedactionStatus::NeedsRaster));
    for opts in [
        EditOptions {
            max_input_bytes: 0,
            ..EditOptions::default()
        },
        EditOptions {
            max_regions: 0,
            ..EditOptions::default()
        },
        EditOptions {
            max_decompressed_bytes: 1,
            ..EditOptions::default()
        },
    ] {
        assert!(redact_text_regions_with(&input, &[region(0)], &opts).is_err());
    }
}

#[test]
fn empty_regions_can_be_covered_and_images_elsewhere_are_allowed() {
    let mut f = Fixture::new();
    let page = f.text_page(TEXT);
    xobject(&mut f, page, "Image");
    append(&mut f, page, b" q 20 0 0 20 10 10 cm /Im Do Q");
    let mut empty = region(0);
    empty.y = 500.;
    let result = redact_text_regions(&f.bytes(), &[empty]).unwrap();
    assert_eq!(result.pages[0].status, PageRedactionStatus::Redacted);
    let doc = Document::load_mem(&result.output).unwrap();
    let text = doc.extract_text(&[1]).unwrap();
    assert!(text.contains("Secreto"));
    assert!(text.contains("Publico"));
}

#[test]
fn malformed_contents_and_text_do_not_produce_false_safe_pages() {
    for value in [
        Object::Integer(3),
        Object::Reference((999, 0)),
        Object::Dictionary(dictionary! {}),
    ] {
        let mut f = Fixture::new();
        let page = f.text_page(TEXT);
        f.doc
            .get_dictionary_mut(page)
            .unwrap()
            .set("Contents", value);
        assert_rejected(&f.bytes(), "inspection_incomplete");
    }
    for extra in [
        b" BT /F1 (bad) Tf (x) Tj ET".as_slice(),
        b" BT [true] TJ ET",
        b" BT (x) Tj",
        b" 2 3 cm",
    ] {
        let mut f = Fixture::new();
        let page = f.text_page(TEXT);
        append(&mut f, page, extra);
        assert_rejected(&f.bytes(), "inspection_incomplete");
    }
}

#[test]
fn marked_content_and_budgets_never_approve_an_incomplete_inspection() {
    let mut f = Fixture::new();
    f.text_page(
        b"/Span << /ActualText (Secreto) >> BDC BT /F1 12 Tf 100 700 Td (Secreto) Tj ET EMC",
    );
    assert_rejected(&f.bytes(), "residual_risk:actual_text");
    let mut f = Fixture::new();
    f.text_page(TEXT);
    let input = f.bytes();
    let mut opts = EditOptions::default();
    opts.budget.max_inspected_objects = 0;
    let result = redact_text_regions_with(&input, &[region(0)], &opts).unwrap();
    assert_eq!(result.output, input);
    assert_eq!(result.pages[0].status, PageRedactionStatus::NeedsRaster);
    assert!(result.pages[0]
        .reasons
        .contains(&"inspection_incomplete".into()));
}

#[test]
fn contents_arrays_and_graphics_state_across_streams_are_supported() {
    let mut f = Fixture::new();
    let page = f.text_page(b"q 1 0 0 1 100 700 cm");
    let first = f.doc.get_page_contents(page)[0];
    let second = f.content_stream(
        dictionary! {},
        b"BT /F1 12 Tf (Secreto) Tj 100 0 Td (Publico) Tj ET Q",
    );
    f.doc.get_dictionary_mut(page).unwrap().set(
        "Contents",
        vec![Object::Reference(first), Object::Reference(second)],
    );
    let result = redact_text_regions(&f.bytes(), &[region(0)]).unwrap();
    assert_eq!(
        result.pages[0].status,
        PageRedactionStatus::Redacted,
        "{:?}",
        result.pages
    );
    let doc = Document::load_mem(&result.output).unwrap();
    assert!(!doc.objects.contains_key(&first));
    assert!(!doc.objects.contains_key(&second));
    let text = doc.extract_text(&[1]).unwrap();
    assert!(!text.contains("Secreto"));
    assert!(text.contains("Publico"));
}
