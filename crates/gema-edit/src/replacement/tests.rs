//! Pruebas del reemplazo de texto.

use super::*;
use crate::test_support::Fixture;
use lopdf::{dictionary, Object, Stream};

fn region(id: &str, page: u32, x: f64, y: f64, width: f64, height: f64) -> TextRegion {
    TextRegion {
        id: id.into(),
        page,
        x,
        y,
        width,
        height,
    }
}

fn unicode_body(entries: &[(&str, &str)]) -> Vec<u8> {
    let mut body = format!("{} beginbfchar\n", entries.len()).into_bytes();
    for (code, unicode) in entries {
        body.extend_from_slice(format!(" <{code}> <{unicode}>\n").as_bytes());
    }
    body.extend_from_slice(b"endbfchar\n");
    body
}

fn to_unicode(fx: &mut Fixture, entries: &[(&str, &str)]) -> Object {
    fx.doc
        .add_object(Stream::new(dictionary! {}, unicode_body(entries)))
        .into()
}

fn compressed_to_unicode(fx: &mut Fixture, entries: &[(&str, &str)]) -> Object {
    let mut stream = Stream::new(dictionary! {}, unicode_body(entries));
    let _ = stream.compress();
    fx.doc.add_object(stream).into()
}

fn font(fx: &mut Fixture, base: &str, unicode: Object, width_count: usize) -> Object {
    let widths = vec![500.into(); width_count];
    fx.doc
        .add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "TrueType",
            "BaseFont" => base,
            "FirstChar" => 48,
            "Widths" => widths,
            "ToUnicode" => unicode,
        })
        .into()
}

fn scope_fixture() -> (Vec<u8>, Vec<u8>) {
    let mut fx = Fixture::new();
    let f1_unicode = to_unicode(&mut fx, &[("30", "0030"), ("31", "0031")]);
    let f1 = font(&mut fx, "SubsetFont", f1_unicode, 2);
    let f2_unicode = to_unicode(&mut fx, &[("30", "0030"), ("31", "0031"), ("32", "0032")]);
    let f2 = font(&mut fx, "SubsetFont", f2_unicode, 3);
    let safe_resources = Some(dictionary! { "Font" => dictionary! { "F1" => f1.clone() } });
    let shared = fx.content_stream(
        dictionary! {},
        b"BT /F1 10 Tf 1 0 0 1 100 700 Tm [(01) 40 (1)] TJ ET",
    );
    fx.add_page(shared, safe_resources.clone(), vec![]);
    fx.add_page(shared, safe_resources, vec![]);
    let other = fx.content_stream(
        dictionary! {},
        b"BT /F1 10 Tf 1 0 0 1 100 700 Tm (02) Tj ET",
    );
    fx.add_page(
        other,
        Some(dictionary! { "Font" => dictionary! { "F1" => f2.clone() } }),
        vec![],
    );
    let semantics = fx.content_stream(
        dictionary! {},
        b"BT /F1 10 Tf 1 0 0 1 100 700 Tm /Span <</ActualText (01)>> BDC (01) Tj EMC ET",
    );
    fx.add_page(
        semantics,
        Some(dictionary! { "Font" => dictionary! { "F1" => f1.clone() } }),
        vec![],
    );
    let clipping = fx.content_stream(
        dictionary! {},
        b"BT 4 Tr /F1 10 Tf 1 0 0 1 100 700 Tm (01) Tj ET",
    );
    fx.add_page(
        clipping,
        Some(dictionary! { "Font" => dictionary! { "F1" => f1.clone() } }),
        vec![],
    );
    let mixed = fx.content_stream(
        dictionary! {},
        b"BT /F1 10 Tf 1 0 0 1 100 700 Tm (0) Tj /F2 10 Tf (1) Tj ET",
    );
    fx.add_page(
        mixed,
        Some(dictionary! { "Font" => dictionary! { "F1" => f1, "F2" => f2 } }),
        vec![],
    );
    let page_one_before = fx.doc.get_page_content(fx.page_ids[1]).unwrap();
    (fx.bytes(), page_one_before)
}

fn replacement(id: &str, page: u32, new_text: &str) -> TextReplacement {
    TextReplacement {
        region: region(id, page, 99.0, 695.0, 12.0, 17.0),
        new_text: new_text.into(),
        expected_text: Some("01".into()),
    }
}

fn varying_width_fixture() -> Vec<u8> {
    let mut fx = Fixture::new();
    let unicode = to_unicode(&mut fx, &[("30", "0030"), ("31", "0031")]);
    let font = fx.doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "TrueType",
        "BaseFont" => "SubsetFont",
        "FirstChar" => 48,
        "Widths" => vec![50.into(), 500.into()],
        "ToUnicode" => unicode,
    });
    let content = fx.content_stream(
        dictionary! {},
        b"BT /F1 10 Tf 1 0 0 1 100 700 Tm [(01) -100 (1)] TJ ET",
    );
    fx.add_page(
        content,
        Some(dictionary! { "Font" => dictionary! { "F1" => font } }),
        vec![],
    );
    fx.bytes()
}

fn varying_replacement(new_text: &str) -> TextReplacement {
    TextReplacement {
        region: region("varying", 0, 99.0, 695.0, 5.0, 17.0),
        new_text: new_text.into(),
        expected_text: Some("01".into()),
    }
}

fn kerning_fixture() -> Vec<u8> {
    let mut fx = Fixture::new();
    let unicode = to_unicode(&mut fx, &[("30", "0030"), ("31", "0031"), ("32", "0032")]);
    let font = fx.doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "TrueType",
        "BaseFont" => "SubsetFont",
        "FirstChar" => 48,
        "Widths" => vec![500.into(), 500.into(), 550.into()],
        "ToUnicode" => unicode,
    });
    let content = fx.content_stream(
        dictionary! {},
        b"BT /F1 10 Tf 1 0 0 1 100 700 Tm [(0) 40 (1) -100 (2)] TJ ET",
    );
    fx.add_page(
        content,
        Some(dictionary! { "Font" => dictionary! { "F1" => font } }),
        vec![],
    );
    fx.bytes()
}

fn tagged_without_actual_text_fixture() -> Vec<u8> {
    let mut fx = Fixture::new();
    let unicode = to_unicode(&mut fx, &[("30", "0030"), ("31", "0031")]);
    let font = font(&mut fx, "SubsetFont", unicode, 2);
    let content = fx.content_stream(
        dictionary! {},
        b"BT /F1 10 Tf 1 0 0 1 100 700 Tm (01) Tj ET",
    );
    fx.add_page(
        content,
        Some(dictionary! { "Font" => dictionary! { "F1" => font } }),
        vec![],
    );
    let struct_tree = fx
        .doc
        .add_object(dictionary! { "Type" => "StructTreeRoot" });
    fx.set_catalog("StructTreeRoot", struct_tree);
    fx.bytes()
}

fn negative_vertical_scale_fixture() -> Vec<u8> {
    let mut fx = Fixture::new();
    let unicode = to_unicode(&mut fx, &[("30", "0030"), ("31", "0031")]);
    let font = font(&mut fx, "SubsetFont", unicode, 2);
    let content = fx.content_stream(
        dictionary! {},
        b"BT /F1 10 Tf 1 0 0 -1 100 700 Tm (01) Tj ET",
    );
    fx.add_page(
        content,
        Some(dictionary! { "Font" => dictionary! { "F1" => font } }),
        vec![],
    );
    fx.bytes()
}

fn direct_text_with_form_fixture() -> Vec<u8> {
    let mut fx = Fixture::new();
    let unicode = to_unicode(&mut fx, &[("30", "0030"), ("31", "0031")]);
    let font = font(&mut fx, "SubsetFont", unicode, 2);
    let form = fx.doc.add_object(lopdf::Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "Group" => dictionary! { "S" => "Transparency" }, // no se puede volcar
            "BBox" => vec![0.into(), 0.into(), 10.into(), 10.into()]
        },
        b"BT /F1 10 Tf (form text) Tj ET".to_vec(),
    ));
    let content = fx.content_stream(
        dictionary! {},
        b"q /Fx1 Do Q BT /F1 10 Tf 1 0 0 1 100 700 Tm (01) Tj ET",
    );
    let resources = dictionary! {
        "Font" => dictionary! { "F1" => font },
        "XObject" => dictionary! { "Fx1" => form },
    };
    fx.add_page(content, Some(resources), vec![]);
    fx.bytes()
}

fn compressed_tounicode_fixture() -> Vec<u8> {
    let mut fx = Fixture::new();
    let unicode = compressed_to_unicode(&mut fx, &[("30", "0030"), ("31", "0031")]);
    let font = font(&mut fx, "SubsetFont", unicode, 2);
    let content = fx.content_stream(
        dictionary! {},
        b"BT /F1 10 Tf 1 0 0 1 100 700 Tm (01) Tj ET",
    );
    fx.add_page(
        content,
        Some(dictionary! { "Font" => dictionary! { "F1" => font } }),
        vec![],
    );
    fx.bytes()
}

fn ambiguous_mapping_fixture() -> Vec<u8> {
    let mut fx = Fixture::new();
    let unicode = to_unicode(&mut fx, &[("30", "0030"), ("31", "0030"), ("32", "0031")]);
    let font = font(&mut fx, "SubsetFont", unicode, 3);
    let content = fx.content_stream(
        dictionary! {},
        b"BT /F1 10 Tf 1 0 0 1 100 700 Tm (0) Tj ET BT /F1 10 Tf 1 0 0 1 200 700 Tm (1) Tj ET",
    );
    fx.add_page(
        content,
        Some(dictionary! { "Font" => dictionary! { "F1" => font } }),
        vec![],
    );
    fx.bytes()
}

fn fontless_scan_fixture() -> Vec<u8> {
    let mut fx = Fixture::new();
    let large_content = vec![b' '; 128 * 1024];
    for _ in 0..3 {
        let content = fx.content_stream(dictionary! {}, &large_content);
        fx.add_page(content, None, vec![]);
    }

    let unicode = to_unicode(&mut fx, &[("30", "0030"), ("31", "0031")]);
    let target_font = font(&mut fx, "SubsetFont", unicode, 2);
    let target_content = fx.content_stream(
        dictionary! {},
        b"BT /F1 10 Tf 1 0 0 1 100 700 Tm (01) Tj ET",
    );
    fx.add_page(
        target_content,
        Some(dictionary! { "Font" => dictionary! { "F1" => target_font } }),
        vec![],
    );

    for _ in 0..3 {
        let content = fx.content_stream(dictionary! {}, &large_content);
        fx.add_page(content, None, vec![]);
    }
    fx.bytes()
}

fn first_page_text(bytes: &[u8]) -> (Document, PageText) {
    let doc = Document::load_mem(bytes).unwrap();
    let page = doc.get_pages()[&1];
    let content = Content::decode(&doc.get_page_content(page).unwrap()).unwrap();
    let text = interpret_content(&doc, page, &content).unwrap();
    (doc, text)
}

fn tj_numbers(content: &Content) -> Vec<f64> {
    content
        .operations
        .iter()
        .filter(|operation| operation.operator == "TJ")
        .flat_map(|operation| operation.operands.iter())
        .filter_map(|operand| match operand {
            Object::Array(items) => Some(items),
            _ => None,
        })
        .flat_map(|items| items.iter())
        .filter_map(|item| match item {
            Object::Integer(value) => Some(*value as f64),
            Object::Real(value) => Some(f64::from(*value)),
            _ => None,
        })
        .collect()
}

#[test]
fn cmap_parser_reads_bfchar() {
    let map = parse_tounicode(b"1 beginbfchar <0001> <0031> endbfchar");
    assert_eq!(map.get(&vec![0, 1]), Some(&"1".to_string()));
}

#[test]
fn cmap_parser_skips_dictionary_delimiters() {
    let map = parse_tounicode(
        b"1 beginbfchar << /Registry (Adobe) /Ordering (UCS) >> <0001> <0031> endbfchar",
    );
    assert_eq!(map.get(&vec![0, 1]), Some(&"1".to_string()));
}

#[test]
fn replacement_emits_negative_tj_for_shorter_text() {
    let input = varying_width_fixture();
    let result =
        replace_text_glyphs(&input, &[varying_replacement("1")], &EditOptions::default()).unwrap();
    assert_eq!(result.replacements[0].status, ReplacementStatus::Replaced);
    assert_eq!(result.replacements[0].original_advance, Some(5.5));
    assert_eq!(result.replacements[0].new_advance, Some(5.0));
    assert_eq!(result.replacements[0].tj_delta, Some(-50.0));

    let (_, before) = first_page_text(&input);
    let (output_doc, after) = first_page_text(&result.output);
    assert!((before.glyphs[2].origin.0 - after.glyphs[1].origin.0).abs() <= 0.01);
    let output_content = Content::decode(
        &output_doc
            .get_page_content(output_doc.get_pages()[&1])
            .unwrap(),
    )
    .unwrap();
    let numbers = tj_numbers(&output_content);
    assert!(numbers
        .iter()
        .any(|value| (*value + 50.0).abs() <= f64::EPSILON));
    assert!(numbers
        .iter()
        .any(|value| (*value + 100.0).abs() <= f64::EPSILON));
}

#[test]
fn replacement_emits_positive_tj_for_longer_text() {
    let input = varying_width_fixture();
    let result = replace_text_glyphs(
        &input,
        &[varying_replacement("010")],
        &EditOptions::default(),
    )
    .unwrap();
    assert_eq!(result.replacements[0].status, ReplacementStatus::Replaced);
    assert_eq!(result.replacements[0].original_advance, Some(5.5));
    assert_eq!(result.replacements[0].new_advance, Some(6.0));
    assert_eq!(result.replacements[0].tj_delta, Some(50.0));
    let output_doc = Document::load_mem(&result.output).unwrap();
    let output_content = Content::decode(
        &output_doc
            .get_page_content(output_doc.get_pages()[&1])
            .unwrap(),
    )
    .unwrap();
    let numbers = tj_numbers(&output_content);
    assert!(numbers
        .iter()
        .any(|value| (*value - 50.0).abs() <= f64::EPSILON));
}

#[test]
fn replacement_rewrites_multiple_tj_operands_and_keeps_external_kerning() {
    let input = kerning_fixture();
    let replacement = TextReplacement {
        region: region("kerning", 0, 99.0, 695.0, 11.0, 17.0),
        new_text: "12".into(),
        expected_text: Some("01".into()),
    };
    let result = replace_text_glyphs(&input, &[replacement], &EditOptions::default()).unwrap();

    assert_eq!(result.replacements[0].status, ReplacementStatus::Replaced);
    assert_eq!(result.replacements[0].original_advance, Some(9.6));
    assert_eq!(result.replacements[0].new_advance, Some(10.5));
    assert!((result.replacements[0].tj_delta.unwrap() - 90.0).abs() < 1e-9);

    let (before_doc, before) = first_page_text(&input);
    let (after_doc, after) = first_page_text(&result.output);
    assert!((before.glyphs[2].origin.0 - after.glyphs[2].origin.0).abs() <= 0.01);
    let output_content = Content::decode(
        &after_doc
            .get_page_content(after_doc.get_pages()[&1])
            .unwrap(),
    )
    .unwrap();
    let numbers = tj_numbers(&output_content);
    assert!(numbers
        .iter()
        .any(|value| (*value - 90.0).abs() <= f64::EPSILON));
    assert!(numbers
        .iter()
        .any(|value| (*value + 100.0).abs() <= f64::EPSILON));
    assert!(before_doc
        .get_page_content(before_doc.get_pages()[&1])
        .unwrap()
        .windows(3)
        .any(|bytes| bytes == b"(2)"));
}

#[test]
fn tagged_document_without_actual_text_can_replace() {
    let input = tagged_without_actual_text_fixture();
    let replacement = TextReplacement {
        region: region("tagged", 0, 99.0, 695.0, 12.0, 17.0),
        new_text: "11".into(),
        expected_text: Some("01".into()),
    };
    let result = replace_text_glyphs(&input, &[replacement], &EditOptions::default()).unwrap();

    assert_eq!(result.replacements[0].status, ReplacementStatus::Replaced);
    assert!(result.modified);
}

#[test]
fn replacement_accepts_negative_vertical_text_scale() {
    let input = negative_vertical_scale_fixture();
    let replacement = TextReplacement {
        region: region("negative-vertical-scale", 0, 99.0, 695.0, 12.0, 17.0),
        new_text: "10".into(),
        expected_text: Some("01".into()),
    };
    let result = replace_text_glyphs(&input, &[replacement], &EditOptions::default()).unwrap();

    assert_eq!(result.replacements[0].status, ReplacementStatus::Replaced);
    assert_eq!(result.replacements[0].original_text.as_deref(), Some("01"));
    assert!(result.modified);
}

#[test]
fn replacement_keeps_direct_text_editable_beside_form_xobject() {
    let input = direct_text_with_form_fixture();
    let replacement = TextReplacement {
        region: region("direct-beside-form", 0, 99.0, 695.0, 12.0, 17.0),
        new_text: "10".into(),
        expected_text: Some("01".into()),
    };
    let result = replace_text_glyphs(&input, &[replacement], &EditOptions::default()).unwrap();

    assert_eq!(result.replacements[0].status, ReplacementStatus::Replaced);
    assert_eq!(result.replacements[0].original_text.as_deref(), Some("01"));
    assert!(result
        .residual_risks
        .iter()
        .any(|risk| matches!(risk, ResidualRisk::FormXObject { name, .. } if name == "Fx1")));
    assert!(result.modified);
}

#[test]
fn replacement_reads_compressed_tounicode_streams() {
    let input = compressed_tounicode_fixture();
    let replacement = TextReplacement {
        region: region("compressed-tounicode", 0, 99.0, 695.0, 12.0, 17.0),
        new_text: "10".into(),
        expected_text: Some("01".into()),
    };
    let result = replace_text_glyphs(&input, &[replacement], &EditOptions::default()).unwrap();

    assert_eq!(result.replacements[0].status, ReplacementStatus::Replaced);
    assert_eq!(result.replacements[0].original_text.as_deref(), Some("01"));
    assert!(result.modified);
}

#[test]
fn layout_limit_allows_narrower_text() {
    let input = varying_width_fixture();
    let options = EditOptions {
        max_width_delta_em: 0.04,
        ..EditOptions::default()
    };
    let result = replace_text_glyphs(&input, &[varying_replacement("1")], &options).unwrap();
    assert_eq!(result.replacements[0].status, ReplacementStatus::Replaced);
    assert!(result.modified);
}

#[test]
fn layout_limit_rejects_wider_text_that_would_hit_next_glyph() {
    let input = varying_width_fixture();
    let options = EditOptions {
        max_width_delta_em: 100.0,
        ..EditOptions::default()
    };
    let result = replace_text_glyphs(&input, &[varying_replacement("11")], &options).unwrap();
    assert_eq!(
        result.replacements[0].status,
        ReplacementStatus::SkippedLayout
    );
    assert_eq!(result.output, input);
    assert!(!result.modified);
}

#[test]
fn layout_limit_accepts_wider_text_within_measured_gap() {
    let input = varying_width_fixture();
    let options = EditOptions {
        max_width_delta_em: 0.04,
        ..EditOptions::default()
    };
    let result = replace_text_glyphs(&input, &[varying_replacement("010")], &options).unwrap();
    assert_eq!(result.replacements[0].status, ReplacementStatus::Replaced);
    assert_eq!(result.replacements[0].tj_delta, Some(50.0));
    assert!(result.modified);
}

#[test]
fn ambiguous_mapping_is_readable_but_not_writable() {
    let input = ambiguous_mapping_fixture();
    let replacement = TextReplacement {
        region: region("ambiguous", 0, 99.0, 695.0, 12.0, 17.0),
        new_text: "0".into(),
        expected_text: Some("0".into()),
    };
    let result = replace_text_glyphs(&input, &[replacement], &EditOptions::default()).unwrap();

    assert_eq!(
        result.replacements[0].status,
        ReplacementStatus::SkippedAmbiguousMapping
    );
    assert_eq!(result.replacements[0].original_text.as_deref(), Some("0"));
    assert_eq!(result.output, input);
    assert!(!result.modified);
}

#[test]
fn stale_selection_is_byte_identical() {
    let input = varying_width_fixture();
    let replacement = TextReplacement {
        expected_text: Some("00".into()),
        ..varying_replacement("1")
    };
    let result = replace_text_glyphs(&input, &[replacement], &EditOptions::default()).unwrap();
    assert_eq!(
        result.replacements[0].status,
        ReplacementStatus::SkippedStaleSelection
    );
    assert_eq!(result.replacements[0].original_text, Some("01".into()));
    assert_eq!(result.output, input);
    assert!(!result.modified);
}

#[test]
fn scan_skips_large_pages_without_the_selected_font_and_reuses_cache() {
    let input = fontless_scan_fixture();
    let replacements = (0..3)
        .map(|index| TextReplacement {
            region: region(&format!("missing-{index}"), 3, 99.0, 695.0, 12.0, 17.0),
            new_text: "2".into(),
            expected_text: Some("01".into()),
        })
        .collect::<Vec<_>>();
    let options = EditOptions {
        budget: crate::options::ObjectBudget {
            max_streams: 1,
            max_total_decompressed_bytes: 1024,
            ..crate::options::ObjectBudget::default()
        },
        ..EditOptions::default()
    };

    let result = replace_text_glyphs(&input, &replacements, &options).unwrap();

    assert_eq!(result.output, input);
    assert!(!result.modified);
    for report in &result.replacements {
        assert_eq!(report.status, ReplacementStatus::SkippedNoReusableCode);
        assert_eq!(report.scanned_pages, 1);
        assert!(report.scan_incomplete);
    }
}

#[test]
fn scope_fence_covers_the_nine_required_assertions() {
    let (input, page_one_before) = scope_fixture();
    let replacements = vec![
        replacement("safe", 0, "10"),
        replacement("clip", 4, "10"),
        TextReplacement {
            expected_text: Some("10".into()),
            ..replacement("missing", 0, "2")
        },
        replacement("semantics", 3, "10"),
        replacement("mixed", 5, "10"),
    ];
    let result = replace_text_glyphs(&input, &replacements, &EditOptions::default()).unwrap();

    assert_eq!(result.replacements[0].status, ReplacementStatus::Replaced);
    assert_eq!(
        result.replacements[1].status,
        ReplacementStatus::SkippedUnsupportedText
    );
    assert_eq!(
        result.replacements[2].status,
        ReplacementStatus::SkippedNoReusableCode
    );
    assert_ne!(result.replacements[2].status, ReplacementStatus::Replaced);
    assert_eq!(
        result.replacements[3].status,
        ReplacementStatus::SkippedSemantics
    );
    assert_eq!(
        result.replacements[4].status,
        ReplacementStatus::SkippedUnsupportedText
    );

    let output_doc = Document::load_mem(&result.output).unwrap();
    let input_doc = Document::load_mem(&input).unwrap();
    assert_eq!(
        input_doc
            .get_page_content(input_doc.get_pages()[&(2)])
            .unwrap(),
        output_doc
            .get_page_content(output_doc.get_pages()[&(2)])
            .unwrap()
    );
    let before = input_doc
        .get_page_content(input_doc.get_pages()[&(1)])
        .unwrap();
    let after = output_doc
        .get_page_content(output_doc.get_pages()[&(1)])
        .unwrap();
    assert_ne!(before, after);
    assert_eq!(
        page_one_before,
        output_doc
            .get_page_content(output_doc.get_pages()[&(2)])
            .unwrap()
    );
    let other_definition = input_doc
        .get_page_content(input_doc.get_pages()[&(3)])
        .unwrap();
    assert!(other_definition
        .windows(4)
        .any(|bytes| bytes == b"(02)".as_slice()));
    let mixed_before = input_doc
        .get_page_content(input_doc.get_pages()[&(6)])
        .unwrap();
    let mixed_after = output_doc
        .get_page_content(output_doc.get_pages()[&(6)])
        .unwrap();
    assert_eq!(mixed_before, mixed_after);

    let before_text = interpret_content(
        &input_doc,
        input_doc.get_pages()[&(1)],
        &Content::decode(&before).unwrap(),
    )
    .unwrap();
    let after_text = interpret_content(
        &output_doc,
        output_doc.get_pages()[&(1)],
        &Content::decode(&after).unwrap(),
    )
    .unwrap();
    assert!((before_text.glyphs[2].origin.0 - after_text.glyphs[2].origin.0).abs() <= 0.01);

    let operations = Content::decode(&after).unwrap().operations;
    assert!(operations.iter().any(|operation| {
        operation.operator == "TJ"
            && operation.operands.iter().any(|operand| {
                matches!(operand, Object::Array(items) if items.iter().any(|item| match item {
                    Object::Integer(value) => *value == 40,
                    Object::Real(value) => f64::from(*value) == 40.0,
                    _ => false,
                }))
            })
    }));
}

#[test]
fn shared_stream_replacement_isolated_to_one_page() {
    let (input, _) = scope_fixture();
    let input_doc = Document::load_mem(&input).unwrap();
    let before_page_one = input_doc
        .get_page_content(input_doc.get_pages()[&(2)])
        .unwrap();
    let result = replace_text_glyphs(
        &input,
        &[replacement("safe", 0, "10")],
        &EditOptions::default(),
    )
    .unwrap();
    assert_eq!(result.replacements[0].status, ReplacementStatus::Replaced);
    assert!(result
        .residual_risks
        .iter()
        .any(|risk| risk.kind() == "shared_content_stream"));
    let output_doc = Document::load_mem(&result.output).unwrap();
    assert_eq!(
        before_page_one,
        output_doc
            .get_page_content(output_doc.get_pages()[&(2)])
            .unwrap()
    );
    assert_ne!(
        input_doc
            .get_page_content(input_doc.get_pages()[&(1)])
            .unwrap(),
        output_doc
            .get_page_content(output_doc.get_pages()[&(1)])
            .unwrap()
    );
}

#[test]
fn rejected_replacement_is_byte_identical() {
    let (input, _) = scope_fixture();
    let result = replace_text_glyphs(
        &input,
        &[replacement("missing", 0, "2")],
        &EditOptions::default(),
    )
    .unwrap();
    assert_eq!(
        result.replacements[0].status,
        ReplacementStatus::SkippedNoReusableCode
    );
    assert_eq!(result.output, input);
    assert!(!result.modified);
}

#[cfg(feature = "serde")]
#[test]
fn replacement_report_golden() {
    let result = ReplacementResult {
        output: Vec::new(),
        replacements: vec![
            ReplacementReport {
                id: "ok".into(),
                page: 0,
                status: ReplacementStatus::Replaced,
                replaced_glyphs: 2,
                original_text: Some("01".into()),
                new_text: "10".into(),
                original_advance: Some(10.0),
                new_advance: Some(10.0),
                tj_delta: Some(0.0),
                scanned_pages: 1,
                scan_incomplete: false,
            },
            ReplacementReport {
                id: "missing".into(),
                page: 0,
                status: ReplacementStatus::SkippedNoReusableCode,
                replaced_glyphs: 0,
                original_text: Some("01".into()),
                new_text: "2".into(),
                original_advance: None,
                new_advance: None,
                tj_delta: None,
                scanned_pages: 8,
                scan_incomplete: true,
            },
            ReplacementReport {
                id: "semantic".into(),
                page: 3,
                status: ReplacementStatus::SkippedSemantics,
                replaced_glyphs: 0,
                original_text: None,
                new_text: "10".into(),
                original_advance: None,
                new_advance: None,
                tj_delta: None,
                scanned_pages: 0,
                scan_incomplete: false,
            },
        ],
        residual_risks: Vec::new(),
        inspection_incomplete: false,
        inspection_gaps: Vec::new(),
        modified: true,
        signature: SignatureIndicators::default(),
    };
    let path = format!(
        "{}/tests/golden/replacement-v1.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let actual = serde_json::to_string_pretty(&result.report()).unwrap() + "\n";
    let expected = std::fs::read_to_string(&path)
        .unwrap_or_else(|_| panic!("falta {path}; generar con UPDATE_GOLDEN=1"));
    assert_eq!(
            actual,
            expected,
            "el esquema v{REPLACEMENT_REPORT_SCHEMA_VERSION} cambió; si es intencional, subir la versión y regenerar"
        );
}

#[test]
fn review_2_replacement_prunes_orphan_content() {
    let input = varying_width_fixture();
    let mut doc = Document::load_mem(&input).unwrap();
    let orphan = doc.add_object(Stream::new(
        dictionary! {},
        b"BT (secreto viejo) Tj ET".to_vec(),
    ));
    let mut input = Vec::new();
    doc.save_to(&mut input).unwrap();
    let result = replace_text_glyphs(
        &input,
        &[varying_replacement("10")],
        &EditOptions::default(),
    )
    .unwrap();
    assert!(result.modified);
    assert!(!Document::load_mem(&result.output)
        .unwrap()
        .objects
        .contains_key(&orphan));
}

/// Textos extraídos con el ToUnicode de la fuente vigente en cada página.
fn page_text(pdf: &[u8], page: u32) -> String {
    let doc = Document::load_mem(pdf).unwrap();
    let id = doc.get_pages()[&(page + 1)];
    let fonts = font_definitions(&doc, id).unwrap();
    let content = Content::decode(&doc.get_page_content(id).unwrap()).unwrap();
    let text = interpret_content(&doc, id, &content).unwrap();
    text.glyphs
        .iter()
        .map(|g| fonts[&g.font_res_name].mapping[&glyph_bytes(&content, g).unwrap()].clone())
        .collect()
}

#[test]
fn second_replacement_never_takes_codes_from_another_font() {
    // Contenido, F1 y F2 contiguos: al borrar el contenido viejo, F2 pasa a
    // ocupar en memoria el lugar de F1. En F2 el código 0x32 es «2»; en F1, «9».
    let mut fx = Fixture::new();
    let first = fx.content_stream(
        dictionary! {},
        b"BT /F1 10 Tf 1 0 0 1 100 700 Tm (01) Tj 0 -100 Td (2) Tj ET",
    );
    let f1 = fx.doc.new_object_id();
    let f2 = fx.doc.new_object_id();
    let u1 = to_unicode(&mut fx, &[("30", "0030"), ("31", "0031"), ("32", "0039")]);
    let u2 = to_unicode(&mut fx, &[("30", "0030"), ("31", "0031"), ("32", "0032")]);
    for (id, unicode) in [(f1, u1), (f2, u2)] {
        let source = font(&mut fx, "SubsetFont", unicode, 3)
            .as_reference()
            .unwrap();
        let dict = fx.doc.objects.remove(&source).unwrap();
        fx.doc.objects.insert(id, dict);
    }
    let fonts = |id: ObjectId| Some(dictionary! { "Font" => dictionary! { "F1" => id } });
    fx.add_page(first, fonts(f1), vec![]);
    let other = fx.content_stream(dictionary! {}, b"BT /F1 10 Tf 1 0 0 1 100 700 Tm (2) Tj ET");
    fx.add_page(other, fonts(f2), vec![]);

    let expect = |text: &str, new: &str| TextReplacement {
        expected_text: Some(text.into()),
        ..replacement(text, 0, new)
    };
    let result = replace_text_glyphs(
        &fx.bytes(),
        &[expect("01", "10"), expect("10", "12")],
        &EditOptions::default(),
    )
    .unwrap();
    assert_eq!(result.replacements[0].status, ReplacementStatus::Replaced);
    assert_eq!(page_text(&result.output, 0), "109");
    assert_eq!(
        result.replacements[1].status,
        ReplacementStatus::SkippedNoReusableCode,
        "F1 no tiene ningún «2»"
    );
}
