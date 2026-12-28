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
    let result = redact_text_regions(&f.bytes(), &[region(0)]).unwrap();
    assert_eq!(result.pages[0].status, PageRedactionStatus::Redacted);
    assert!(!result.output.windows(7).any(|w| w == b"Secreto"));
    let mut f = Fixture::new();
    let page = f.text_page(b"/Span /P BDC BT /F1 12 Tf 100 700 Td (Secreto) Tj ET EMC");
    resource_map(
        &mut f,
        page,
        "Properties",
        dictionary! { "P" => dictionary! { "ActualText" => Object::string_literal("Secreto") } },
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

fn resource_map(f: &mut Fixture, page: lopdf::ObjectId, kind: &str, map: lopdf::Dictionary) {
    f.doc
        .get_dictionary_mut(page)
        .unwrap()
        .get_mut(b"Resources")
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set(kind, map);
}

fn assert_redacted(input: &[u8]) {
    let result = redact_text_regions(input, &[region(0)]).unwrap();
    assert_eq!(
        result.pages[0].status,
        PageRedactionStatus::Redacted,
        "{:?}",
        result.pages
    );
    assert!(result.pages[0].reasons.is_empty());
    let doc = Document::load_mem(&result.output).unwrap();
    let text = doc.extract_text(&[1]).unwrap();
    assert!(!text.contains("Secreto"), "{text}");
    assert!(text.contains("Publico"), "{text}");
}

fn with_graphics_state(key: &str, value: Object) -> Vec<u8> {
    let mut f = Fixture::new();
    let page = f.text_page(&[b"/GS gs ".as_slice(), TEXT].concat());
    let mut state = lopdf::Dictionary::new();
    state.set(key, value);
    let state = f.doc.add_object(state);
    resource_map(&mut f, page, "ExtGState", dictionary! { "GS" => state });
    f.bytes()
}

#[test]
fn extgstate_accepts_each_whitelisted_key_with_valid_values() {
    for (key, value) in [
        ("Type", Object::Name(b"ExtGState".to_vec())),
        ("BM", Object::Name(b"Normal".to_vec())),
        ("BM", Object::Name(b"Compatible".to_vec())),
        ("ca", 0.5.into()),
        ("CA", 0.5.into()),
        ("LW", 2.into()),
        ("LC", 2.into()),
        ("LJ", 2.into()),
        ("ML", 4.into()),
        (
            "D",
            Object::Array(vec![Object::Array(vec![3.into(), 2.into()]), 0.into()]),
        ),
        ("RI", Object::Name(b"Perceptual".to_vec())),
        ("FL", 50.into()),
        ("SM", 0.5.into()),
        ("SA", true.into()),
        ("OP", true.into()),
        ("op", true.into()),
        ("OPM", 1.into()),
        ("SMask", Object::Name(b"None".to_vec())),
    ] {
        assert_redacted(&with_graphics_state(key, value));
    }
}

#[test]
fn extgstate_rejects_each_dangerous_or_unknown_key() {
    for key in [
        "SMask", "TR", "TR2", "Font", "BG", "BG2", "UCR", "UCR2", "HT", "Unknown", "AIS", "TK",
    ] {
        assert_rejected(
            &with_graphics_state(key, Object::Dictionary(dictionary! {})),
            "inspection_incomplete",
        );
    }
    assert_rejected(
        &with_graphics_state("SMask", Object::Name(b"Alpha".to_vec())),
        "inspection_incomplete",
    );
}

#[test]
fn extgstate_validates_values_instead_of_only_the_keys() {
    for (key, value) in [
        ("Type", Object::Name(b"Wrong".to_vec())),
        ("BM", Object::Name(b"Multiply".to_vec())),
        ("ca", 2.into()),
        ("CA", (-1).into()),
        ("LW", (-1).into()),
        ("LC", 3.into()),
        ("LJ", 3.into()),
        ("ML", 0.5.into()),
        (
            "D",
            Object::Array(vec![Object::Array(vec![0.into()]), 0.into()]),
        ),
        (
            "D",
            Object::Array(vec![Object::Array(vec![(-1).into()]), 0.into()]),
        ),
        (
            "D",
            Object::Array(vec![Object::Array(vec![1.into()]), (-1).into()]),
        ),
        ("RI", Object::Name(b"Unknown".to_vec())),
        ("FL", 101.into()),
        ("SM", 2.into()),
        ("SA", 1.into()),
        ("OP", 1.into()),
        ("op", 1.into()),
        ("OPM", 2.into()),
    ] {
        assert_rejected(&with_graphics_state(key, value), "inspection_incomplete");
    }
}

#[test]
fn extgstate_values_are_resolved_with_budget_and_cycles_fail_closed() {
    let mut f = Fixture::new();
    let page = f.text_page(&[b"/GS gs ".as_slice(), TEXT].concat());
    let width = f.doc.add_object(2);
    let state = f.doc.add_object(dictionary! { "LW" => width, "D" => vec![Object::Array(vec![3.into(), 2.into()]), 0.into()] });
    let alias = f.doc.add_object(Object::Reference(state));
    resource_map(&mut f, page, "ExtGState", dictionary! { "GS" => alias });
    assert_redacted(&f.bytes());
    f.doc.objects.insert(state, Object::Reference(alias));
    assert_rejected(&f.bytes(), "inspection_incomplete");
}

#[test]
fn extgstate_stroke_width_miter_caps_and_dashes_affect_bounds_and_restore_with_q() {
    for (dict, ops) in [
        (
            dictionary! { "LW" => 40, "LJ" => 2 },
            b" /GS gs 80 700 m 80 710 l S".as_slice(),
        ),
        (
            dictionary! { "LW" => 2, "ML" => 20, "LJ" => 0 },
            b" /GS gs 80 700 m 80 710 l S",
        ),
        (
            dictionary! { "LW" => 40, "LC" => 2, "D" => vec![Object::Array(vec![3.into(), 20.into()]), 0.into()] },
            b" /GS gs 80 700 m 80 710 l S",
        ),
        (
            dictionary! { "LW" => 40 },
            b" q 2 0 0 1 0 0 cm /GS gs 30 700 m 30 710 l S Q",
        ),
    ] {
        let mut f = Fixture::new();
        let page = f.text_page(TEXT);
        let state = f.doc.add_object(dict);
        resource_map(&mut f, page, "ExtGState", dictionary! { "GS" => state });
        append(&mut f, page, ops);
        assert_rejected(&f.bytes(), "path_in_region");
    }
    let mut f = Fixture::new();
    let page = f.text_page(TEXT);
    let state = f.doc.add_object(dictionary! { "LW" => 100, "ML" => 20 });
    resource_map(&mut f, page, "ExtGState", dictionary! { "GS" => state });
    append(&mut f, page, b" q /GS gs Q 2 w 2 j 80 700 m 80 710 l S");
    assert_redacted(&f.bytes());
    // A 2 pt del eje: LW/2=1 más el margen=1 toca; a 2.1 pt queda fuera.
    for (x, expected) in [
        (93., PageRedactionStatus::NeedsRaster),
        (92.9, PageRedactionStatus::Redacted),
    ] {
        let mut f = Fixture::new();
        let page = f.text_page(TEXT);
        append(
            &mut f,
            page,
            format!(" 2 w 2 j {x} 700 m {x} 710 l S").as_bytes(),
        );
        let result = redact_text_regions(&f.bytes(), &[region(0)]).unwrap();
        assert_eq!(result.pages[0].status, expected);
    }
}

fn icc(f: &mut Fixture, n: i64, alternate: Option<&str>) -> Object {
    let mut dict = dictionary! { "N" => n };
    if let Some(alternate) = alternate {
        dict.set("Alternate", alternate);
    }
    let profile = f.doc.add_object(Stream::new(dict, vec![0; 32]));
    Object::Array(vec![
        Object::Name(b"ICCBased".to_vec()),
        Object::Reference(profile),
    ])
}

#[test]
fn iccbased_and_indexed_device_or_icc_text_are_accepted() {
    for (n, alternate, operands) in [
        (1, "DeviceGray", "0"),
        (3, "DeviceRGB", "0 0 0"),
        (4, "DeviceCMYK", "0 0 0 1"),
    ] {
        for omit_alternate in [false, true] {
            let mut f = Fixture::new();
            let page = f.text_page(&[format!("/CS cs {operands} scn ").as_bytes(), TEXT].concat());
            let color = icc(&mut f, n, (!omit_alternate).then_some(alternate));
            let id = f.doc.add_object(color);
            resource_map(&mut f, page, "ColorSpace", dictionary! { "CS" => id });
            assert_redacted(&f.bytes());
        }
        for use_icc in [false, true] {
            let mut f = Fixture::new();
            let page = f.text_page(&[b"/CS cs 1 scn ".as_slice(), TEXT].concat());
            let base = if use_icc {
                icc(&mut f, n, Some(alternate))
            } else {
                Object::Name(alternate.as_bytes().to_vec())
            };
            let color = Object::Array(vec![
                Object::Name(b"Indexed".to_vec()),
                base,
                1.into(),
                Object::String(vec![0; n as usize * 2], lopdf::StringFormat::Literal),
            ]);
            resource_map(&mut f, page, "ColorSpace", dictionary! { "CS" => color });
            assert_redacted(&f.bytes());
        }
    }
}

#[test]
fn invalid_icc_and_indexed_spaces_are_rejected() {
    for (n, alternate) in [
        (2, "DeviceRGB"),
        (3, "Pattern"),
        (3, "DeviceGray"),
        (3, "Unknown"),
    ] {
        let mut f = Fixture::new();
        let page = f.text_page(&[b"/CS cs 0 0 0 sc ".as_slice(), TEXT].concat());
        let color = icc(&mut f, n, Some(alternate));
        resource_map(&mut f, page, "ColorSpace", dictionary! { "CS" => color });
        assert_rejected(&f.bytes(), "inspection_incomplete");
    }
    for high in [-1, 256] {
        let mut f = Fixture::new();
        let page = f.text_page(&[b"/CS cs 0 sc ".as_slice(), TEXT].concat());
        resource_map(
            &mut f,
            page,
            "ColorSpace",
            dictionary! { "CS" => vec![Object::Name(b"Indexed".to_vec()), Object::Name(b"DeviceRGB".to_vec()), high.into(), Object::String(vec![0; 6], lopdf::StringFormat::Literal)] },
        );
        assert_rejected(&f.bytes(), "inspection_incomplete");
    }
}

#[test]
fn color_aliases_inherited_resources_and_reference_budgets_are_respected() {
    let mut f = Fixture::new();
    let page = f.text_page(&[b"/Alias cs 0 scn ".as_slice(), TEXT].concat());
    let color = icc(&mut f, 1, Some("DeviceGray"));
    let id = f.doc.add_object(color);
    resource_map(
        &mut f,
        page,
        "ColorSpace",
        dictionary! { "Alias" => "CS", "CS" => id },
    );
    let resources = f
        .doc
        .get_dictionary_mut(page)
        .unwrap()
        .remove(b"Resources")
        .unwrap();
    let resources = f.doc.add_object(resources);
    f.set_pages("Resources", resources);
    let input = f.bytes();
    assert_redacted(&input);
    let mut opts = EditOptions::default();
    opts.budget.max_reference_depth = 1;
    let result = redact_text_regions_with(&input, &[region(0)], &opts).unwrap();
    assert_eq!(result.pages[0].status, PageRedactionStatus::NeedsRaster);
    assert_eq!(result.output, input);

    let mut f = Fixture::new();
    let page = f.text_page(&[b"/Alias cs ".as_slice(), TEXT].concat());
    resource_map(
        &mut f,
        page,
        "ColorSpace",
        dictionary! { "Alias" => "Alias" },
    );
    assert_rejected(&f.bytes(), "inspection_incomplete");
}

fn pattern(f: &mut Fixture, page: lopdf::ObjectId) {
    let pattern = f.doc.add_object(Stream::new(
        dictionary! {
            "Type" => "Pattern", "PatternType" => 1, "PaintType" => 1, "TilingType" => 1,
            "BBox" => vec![0.into(), 0.into(), 1.into(), 1.into()], "XStep" => 1, "YStep" => 1,
            "Resources" => dictionary! {},
        },
        b"0 0 1 rg 0 0 1 1 re f".to_vec(),
    ));
    resource_map(f, page, "Pattern", dictionary! { "P" => pattern });
}

#[test]
fn pattern_path_fills_use_path_bounds_and_state_restoration() {
    for (ops, accepted) in [
        (b"q /Pattern cs /P scn 10 10 5 5 re f Q ".as_slice(), true),
        (b"q /Pattern cs /P scn 95 695 50 20 re f Q ", false),
        (b"q /Pattern cs /P scn 10 10 5 5 re f Q /Sh sh ", false),
    ] {
        let mut f = Fixture::new();
        let page = f.text_page(&[ops, TEXT].concat());
        pattern(&mut f, page);
        let input = f.bytes();
        if accepted {
            assert_redacted(&input);
        } else {
            assert_rejected(
                &input,
                if ops.windows(2).any(|w| w == b"sh") {
                    "shading"
                } else {
                    "path_in_region"
                },
            );
        }
    }
}

#[test]
fn separation_devicen_and_pattern_are_rejected_when_used_by_text() {
    for family in ["Separation", "DeviceN", "Pattern"] {
        let mut f = Fixture::new();
        let name = Object::Name(b"Spot".to_vec());
        let color = if family == "Pattern" {
            Object::Name(b"Pattern".to_vec())
        } else {
            Object::Array(vec![
                Object::Name(family.as_bytes().to_vec()),
                if family == "Separation" {
                    name
                } else {
                    Object::Array(vec![name])
                },
                Object::Name(b"DeviceGray".to_vec()),
                Object::Dictionary(dictionary! { "FunctionType" => 2 }),
            ])
        };
        let prefix = if family == "Pattern" {
            b"/CS cs /P scn ".as_slice()
        } else {
            b"/CS cs 0 scn "
        };
        let page = f.text_page(&[prefix, TEXT].concat());
        pattern(&mut f, page);
        resource_map(&mut f, page, "ColorSpace", dictionary! { "CS" => color });
        assert_rejected(&f.bytes(), "text_color_space");
    }
}

#[test]
fn uncolored_path_patterns_and_stroke_colors_obey_text_rendering_mode() {
    let mut f = Fixture::new();
    let page = f.text_page(&[b"q /CS cs 0 0 1 /P scn 10 10 5 5 re f Q ".as_slice(), TEXT].concat());
    pattern(&mut f, page);
    resource_map(
        &mut f,
        page,
        "ColorSpace",
        dictionary! { "CS" => vec![Object::Name(b"Pattern".to_vec()), Object::Name(b"DeviceRGB".to_vec())] },
    );
    let id = f
        .doc
        .get_dictionary(page)
        .unwrap()
        .get(b"Resources")
        .unwrap()
        .as_dict()
        .unwrap()
        .get(b"Pattern")
        .unwrap()
        .as_dict()
        .unwrap()
        .get(b"P")
        .unwrap()
        .as_reference()
        .unwrap();
    let stream = f.doc.get_object_mut(id).unwrap().as_stream_mut().unwrap();
    stream.dict.set("PaintType", 2);
    stream.set_content(b"0 0 1 1 re f".to_vec());
    assert_redacted(&f.bytes());

    let mut f = Fixture::new();
    let page = f.text_page(&[b"/Pattern CS /P SCN 1 Tr ".as_slice(), TEXT].concat());
    pattern(&mut f, page);
    assert_rejected(&f.bytes(), "text_color_space");
}

#[test]
fn malformed_and_unresolved_graphics_resources_fail_closed() {
    for kind in ["ExtGState", "ColorSpace", "Pattern"] {
        let prefix: &[u8] = match kind {
            "ExtGState" => b"/R gs ",
            "ColorSpace" => b"/R cs ",
            _ => b"/Pattern cs /R scn ",
        };
        let mut f = Fixture::new();
        let page = f.text_page(&[prefix, TEXT].concat());
        resource_map(
            &mut f,
            page,
            kind,
            dictionary! { "R" => Object::Reference((999,0)) },
        );
        assert_rejected(&f.bytes(), "inspection_incomplete");
    }
    // El espacio por defecto tampoco puede convertir el negro de la cubierta en un patrón.
    let mut f = Fixture::new();
    let page = f.text_page(TEXT);
    resource_map(
        &mut f,
        page,
        "ColorSpace",
        dictionary! { "DefaultGray" => "Pattern" },
    );
    assert_rejected(&f.bytes(), "inspection_incomplete");

    let mut f = Fixture::new();
    let page = f.text_page(&[b"/CS cs 0 scn ".as_slice(), TEXT].concat());
    resource_map(
        &mut f,
        page,
        "ColorSpace",
        dictionary! { "CS" => vec![Object::Name(b"Indexed".to_vec()), Object::Name(b"DeviceRGB".to_vec()), 1.into(), Object::String(vec![0;1], lopdf::StringFormat::Literal)] },
    );
    assert_rejected(&f.bytes(), "inspection_incomplete");
}

#[test]
fn fractional_line_width_uses_half_width_without_rounding_up() {
    let mut f = Fixture::new();
    let page = f.text_page(TEXT);
    append(&mut f, page, b" 0.5 w 2 j 93.7 700 m 93.7 710 l S");
    assert_redacted(&f.bytes());
}

#[test]
fn large_integer_stroke_geometry_does_not_round_through_f32() {
    let mut f = Fixture::new();
    let page = f.text_page(TEXT);
    let state = f
        .doc
        .add_object(dictionary! { "LW" => 1_000_000_031_i64, "LJ" => 2 });
    resource_map(&mut f, page, "ExtGState", dictionary! { "GS" => state });
    append(&mut f, page, b" /GS gs -499999920 700 m -499999920 710 l S");
    assert_rejected(&f.bytes(), "path_in_region");
    assert_rejected(
        &with_graphics_state("LW", 9_007_199_254_740_993_i64.into()),
        "inspection_incomplete",
    );
}
