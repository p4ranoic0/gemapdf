use gema_edit::{
    redact_text_regions, remove_text_glyphs, PageRedactionStatus, RemovalStatus, TextRegion,
};
use lopdf::{content::Content, dictionary, Document, Object, Stream};
#[path = "../src/test_support.rs"]
mod support;
use support::Fixture;
fn region() -> TextRegion {
    TextRegion {
        id: "r".into(),
        page: 0,
        x: 95.,
        y: 695.,
        width: 65.,
        height: 20.,
    }
}
fn reject(input: &[u8], r: TextRegion) {
    let result = redact_text_regions(input, &[r]).unwrap();
    assert_eq!(
        result.pages[0].status,
        PageRedactionStatus::NeedsRaster,
        "{:?}",
        result.pages
    );
    assert_eq!(result.output, input);
}
#[test]
fn review_1_surviving_ink_with_character_spacing() {
    let mut f = Fixture::new();
    f.text_page(b"BT /F1 12 Tf 10 Tc 100 700 Td (4567) Tj ET");
    reject(
        &f.bytes(),
        TextRegion {
            width: 62.5,
            ..region()
        },
    );
}
#[test]
fn review_2_prunes_orphans_in_redaction_and_removal() {
    for redact in [false, true] {
        let mut f = Fixture::new();
        f.text_page(b"BT /F1 12 Tf 100 700 Td (Secreto) Tj ET");
        let orphan = f
            .doc
            .add_object(Stream::new(dictionary! {}, b"(Secreto viejo) Tj".to_vec()));
        let input = f.bytes();
        let output = if redact {
            redact_text_regions(&input, &[region()]).unwrap().output
        } else {
            remove_text_glyphs(&input, &[region()]).unwrap().output
        };
        assert!(!Document::load_mem(&output)
            .unwrap()
            .objects
            .contains_key(&orphan));
    }
}
#[test]
fn review_3_coalesces_widths_across_strings_and_operators() {
    for text in ["[(S) -20 (E) 15 (C) (X)] TJ", "(S) Tj (E) Tj (C) Tj (X) Tj"] {
        let mut f = Fixture::new();
        f.text_page(format!("BT /F1 12 Tf 100 700 Td {text} ET").as_bytes());
        let result = redact_text_regions(
            &f.bytes(),
            &[TextRegion {
                x: 99.,
                width: 22.,
                ..region()
            }],
        )
        .unwrap();
        assert_eq!(
            result.pages[0].status,
            PageRedactionStatus::Redacted,
            "{:?}",
            result.pages
        );
        let d = Document::load_mem(&result.output).unwrap();
        let content = Content::decode(&d.get_page_content(d.get_pages()[&1]).unwrap()).unwrap();
        let arrays: Vec<_> = content
            .operations
            .iter()
            .filter(|o| o.operator == "TJ")
            .collect();
        assert_eq!(arrays.len(), 1, "{arrays:?}");
        let items = arrays[0].operands[0].as_array().unwrap();
        assert_eq!(
            items
                .iter()
                .filter(|i| matches!(i, Object::Real(_) | Object::Integer(_)))
                .count(),
            1,
            "{items:?}"
        );
    }
}
#[test]
fn review_3_drops_terminal_width_without_dependent_glyphs() {
    let mut f = Fixture::new();
    f.text_page(b"BT /F1 12 Tf 100 700 Td [(S) -20 (E) 15 (C)] TJ ET");
    let result = redact_text_regions(&f.bytes(), &[region()]).unwrap();
    let d = Document::load_mem(&result.output).unwrap();
    let c = Content::decode(&d.get_page_content(d.get_pages()[&1]).unwrap()).unwrap();
    assert!(!c.operations.iter().any(|o| o.operator == "TJ"), "{c:?}");
}
#[test]
fn review_4_structure_text_is_scoped_to_page() {
    for key in ["ActualText", "Alt", "E", "T"] {
        for other_page in [false, true] {
            let mut f = Fixture::new();
            let p = f.text_page(b"BT /F1 12 Tf 100 700 Td (Secreto) Tj ET");
            let second = f.text_page(b"BT ET");
            let mut elem = dictionary! { "Type" => "StructElem", "S" => "P", "Pg" => if other_page { second } else { p } };
            elem.set(key, Object::string_literal("Secreto"));
            let e = f.doc.add_object(elem);
            f.set_catalog("StructTreeRoot", dictionary! { "K" => vec![e.into()] });
            let result = redact_text_regions(&f.bytes(), &[region()]).unwrap();
            assert_eq!(
                result.pages[0].status,
                PageRedactionStatus::Redacted,
                "{key}: {:?}",
                result.pages
            );
            let out = Document::load_mem(&result.output).unwrap();
            assert_eq!(
                out.get_dictionary(e).unwrap().has(key.as_bytes()),
                other_page
            );
        }
    }
}
#[test]
fn review_4_page_private_data_and_bdc_expansion() {
    for key in ["PieceInfo", "Thumb", "Metadata"] {
        let mut f = Fixture::new();
        let p = f.text_page(b"BT /F1 12 Tf 100 700 Td (Secreto) Tj ET");
        let value = if key == "PieceInfo" {
            Object::Dictionary(dictionary! { "Private" => Object::string_literal("Secreto") })
        } else {
            Object::Reference(
                f.doc
                    .add_object(Stream::new(dictionary! {}, b"Secreto".to_vec())),
            )
        };
        f.doc.get_dictionary_mut(p).unwrap().set(key, value);
        let result = redact_text_regions(&f.bytes(), &[region()]).unwrap();
        assert_eq!(
            result.pages[0].status,
            PageRedactionStatus::Redacted,
            "{:?}",
            result.pages
        );
        assert!(!Document::load_mem(&result.output)
            .unwrap()
            .get_dictionary(p)
            .unwrap()
            .has(key.as_bytes()));
    }
    let mut f = Fixture::new();
    f.text_page(b"/Span <</E (Secreto)>> BDC BT /F1 12 Tf 100 700 Td (Secreto) Tj ET EMC");
    let result = redact_text_regions(&f.bytes(), &[region()]).unwrap();
    assert_eq!(result.pages[0].status, PageRedactionStatus::Redacted);
    assert!(!result.output.windows(7).any(|w| w == b"Secreto"));
}
#[test]
fn review_5_negative_font_size_and_horizontal_scale() {
    for parameters in ["/F1 -12 Tf", "/F1 12 Tf -100 Tz", "/F1 12 Tf 0 Tz"] {
        let mut f = Fixture::new();
        f.text_page(format!("BT {parameters} 1 0 0 1 300 400 Tm (Juan) Tj ET").as_bytes());
        reject(
            &f.bytes(),
            TextRegion {
                x: 270.,
                y: 391.,
                width: 31.,
                height: 20.,
                ..region()
            },
        );
    }
}
#[test]
fn review_6_degenerate_annotation_rectangles() {
    for rect in [
        [100, 700, 100, 700],
        [100, 700, 100, 710],
        [100, 700, 110, 700],
    ] {
        let mut f = Fixture::new();
        let p = f.text_page(b"BT /F1 12 Tf 100 700 Td (Secreto) Tj ET");
        let a = f.doc.add_object(dictionary! { "Subtype" => "Text", "Rect" => rect.into_iter().map(Object::Integer).collect::<Vec<_>>(), "Contents" => Object::string_literal("Secreto") });
        f.doc
            .get_dictionary_mut(p)
            .unwrap()
            .set("Annots", vec![a.into()]);
        reject(&f.bytes(), region());
    }
}
#[test]
fn review_25_overlapping_regions_each_count_glyphs() {
    let mut f = Fixture::new();
    f.text_page(b"BT /F1 12 Tf 100 700 Td (Secreto) Tj ET");
    let result = remove_text_glyphs(
        &f.bytes(),
        &[
            region(),
            TextRegion {
                id: "second".into(),
                ..region()
            },
        ],
    )
    .unwrap();
    for r in result.regions {
        assert_eq!(r.status, RemovalStatus::Removed);
        assert_eq!(r.removed_glyphs, 7);
    }
}

#[test]
fn review_1_tight_line_and_neighbor_letter_remain_vector() {
    let mut f = Fixture::new();
    f.text_page(b"BT /F1 12 Tf 100 700 Td (ABC) Tj 30 0 Td (D) Tj 0 -16 Td (Next line) Tj ET");
    let result = redact_text_regions(
        &f.bytes(),
        &[TextRegion {
            x: 99.,
            y: 697.,
            width: 27.,
            height: 14.,
            ..region()
        }],
    )
    .unwrap();
    assert_eq!(
        result.pages[0].status,
        PageRedactionStatus::Redacted,
        "{:?}",
        result.pages
    );
    let d = Document::load_mem(&result.output).unwrap();
    let text = d.extract_text(&[1]).unwrap();
    assert!(text.contains('D') && text.contains("Next line"), "{text}");
}

#[test]
fn review_1_word_spacing_rise_duplicate_and_invisible_text() {
    for text in [
        "BT /F1 12 Tf 30 Tw 100 700 Td (A A) Tj ET",
        "BT /F1 12 Tf 100 0 Td 700 Ts (Secreto) Tj ET",
        "BT /F1 12 Tf 3 Tr 100 700 Td (Secreto) Tj ET",
        "BT /F1 12 Tf 100 700 Td (Secreto) Tj ET BT /F1 12 Tf 100 700 Td (Secreto) Tj ET",
    ] {
        let mut f = Fixture::new();
        f.text_page(text.as_bytes());
        let result = redact_text_regions(&f.bytes(), &[region()]).unwrap();
        assert_eq!(
            result.pages[0].status,
            PageRedactionStatus::Redacted,
            "{text}: {:?}",
            result.pages
        );
        let d = Document::load_mem(&result.output).unwrap();
        assert!(d.extract_text(&[1]).unwrap().trim().is_empty());
    }
}

#[test]
fn review_4_tagged_without_alternative_text_stays_vector() {
    let mut f = Fixture::new();
    let p = f.text_page(b"BT /F1 12 Tf 100 700 Td (Secreto) Tj ET");
    let e = f
        .doc
        .add_object(dictionary! { "Type" => "StructElem", "S" => "P", "Pg" => p, "K" => 0 });
    f.set_catalog("StructTreeRoot", dictionary! { "K" => e });
    let result = redact_text_regions(&f.bytes(), &[region()]).unwrap();
    assert_eq!(
        result.pages[0].status,
        PageRedactionStatus::Redacted,
        "{:?}",
        result.pages
    );
}

#[test]
fn review_25_overlap_blocked_region_does_not_hide_hits_in_other_region() {
    let mut f = Fixture::new();
    f.text_page(b"BT /F1 12 Tf 0 1 -1 0 90 700 Tm (A) Tj 1 0 0 1 100 700 Tm (Secreto) Tj ET");
    let result = remove_text_glyphs(
        &f.bytes(),
        &[
            TextRegion {
                x: 80.,
                width: 80.,
                ..region()
            },
            region(),
        ],
    )
    .unwrap();
    assert_eq!(
        result.regions[0].status,
        RemovalStatus::SkippedUnsupportedText
    );
    assert_eq!(result.regions[1].status, RemovalStatus::Removed);
    assert_eq!(result.regions[1].removed_glyphs, 7);
}

#[test]
fn review_1_stroked_survivor_can_reach_region() {
    let mut f = Fixture::new();
    f.text_page(b"20 w BT /F1 12 Tf 1 Tr 100 700 Td (Secreto) Tj 65 0 Td (X) Tj ET");
    reject(&f.bytes(), region());
}

#[test]
fn review_4_structure_cycles_fail_closed() {
    let mut f = Fixture::new();
    f.text_page(b"BT /F1 12 Tf 100 700 Td (Secreto) Tj ET");
    let cycle = f.doc.new_object_id();
    f.doc.objects.insert(
        cycle,
        Object::Dictionary(dictionary! { "Type" => "StructElem", "K" => cycle }),
    );
    f.set_catalog("StructTreeRoot", dictionary! { "K" => cycle });
    reject(&f.bytes(), region());
}

#[test]
fn review_4_unscoped_structure_text_with_empty_kids_is_sanitized() {
    let mut f = Fixture::new();
    f.text_page(b"BT /F1 12 Tf 100 700 Td (Secreto) Tj ET");
    let e = f.doc.add_object(dictionary! { "Type" => "StructElem", "ActualText" => Object::string_literal("Secreto"), "K" => Vec::<Object>::new() });
    f.set_catalog("StructTreeRoot", dictionary! { "K" => e });
    let result = redact_text_regions(&f.bytes(), &[region()]).unwrap();
    assert_eq!(result.pages[0].status, PageRedactionStatus::Redacted);
    assert!(!Document::load_mem(&result.output)
        .unwrap()
        .get_dictionary(e)
        .unwrap()
        .has(b"ActualText"));
}

#[test]
fn review_4_global_text_surfaces_require_sanitization() {
    for key in ["Info", "Metadata", "EmbeddedFiles", "Outlines", "AcroForm"] {
        let mut f = Fixture::new();
        f.text_page(b"BT /F1 12 Tf 100 700 Td (Secreto) Tj ET");
        let secret = Object::string_literal("SECRET_GLOBAL");
        match key {
            "Info" => {
                let id = f.doc.add_object(dictionary! { "Title" => secret });
                f.doc.trailer.set("Info", id);
            }
            "Metadata" => {
                let id = f.doc.add_object(Stream::new(
                    dictionary! { "Type" => "Metadata", "Subtype" => "XML" },
                    b"<secret>SECRET_GLOBAL</secret>".to_vec(),
                ));
                f.set_catalog("Metadata", id);
            }
            "EmbeddedFiles" => {
                let id = f.doc.add_object(Stream::new(
                    dictionary! { "Type" => "EmbeddedFile" },
                    b"SECRET_GLOBAL".to_vec(),
                ));
                f.set_catalog("Names", dictionary! { "EmbeddedFiles" => dictionary! { "Names" => vec![Object::string_literal("attachment"), Object::Dictionary(dictionary! { "Type" => "Filespec", "EF" => dictionary! { "F" => id } })] } });
            }
            "Outlines" => {
                let first = f.doc.add_object(dictionary! { "Title" => secret });
                f.set_catalog(
                    "Outlines",
                    dictionary! { "First" => first, "Last" => first, "Count" => 1 },
                );
            }
            _ => {
                let field = f.doc.add_object(dictionary! { "FT" => "Tx", "T" => Object::string_literal("other-page-field"), "V" => secret });
                f.set_catalog("AcroForm", dictionary! { "Fields" => vec![field.into()] });
            }
        }
        if matches!(key, "Info" | "Metadata") {
            let result = redact_text_regions(&f.bytes(), &[region()]).unwrap();
            assert_eq!(result.pages[0].status, PageRedactionStatus::Redacted);
            let mut doc = Document::load_mem(&result.output).unwrap();
            doc.decompress();
            let mut bytes = Vec::new();
            doc.save_to(&mut bytes).unwrap();
            assert!(!bytes.windows(13).any(|w| w == b"SECRET_GLOBAL"));
        } else {
            reject(&f.bytes(), region());
        }
    }
}

#[test]
fn review_3_state_changes_cannot_expose_letter_widths() {
    let mut f = Fixture::new();
    f.text_page(
        b"BT /F1 12 Tf 100 700 Td (S) Tj /F1 12 Tf (E) Tj /F1 12 Tf (C) Tj /F1 12 Tf (X) Tj ET",
    );
    reject(
        &f.bytes(),
        TextRegion {
            x: 99.,
            width: 22.,
            ..region()
        },
    );
}
