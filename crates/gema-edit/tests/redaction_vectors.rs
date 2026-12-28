//! Trazos, Form, imágenes inline y texto alternativo: cada caso aceptado va con
//! variantes que intentan dejar una copia del texto o de su forma.
use gema_edit::{redact_text_regions, PageRedactionStatus, TextRegion};
use lopdf::{dictionary, Dictionary, Document, Object, ObjectId, Stream};

#[path = "../src/test_support.rs"]
mod support;
use support::Fixture;

const TEXT: &str = "BT /F1 12 Tf 100 700 Td (Secreto) Tj 100 0 Td (Publico) Tj ET ";

/// Sólo mira bytes: no usa el intérprete que decide qué se borra.
fn assert_no_secret(pdf: &[u8], secret: &[u8]) {
    let doc = Document::load_mem(pdf).unwrap();
    let absent = |bytes: &[u8]| {
        assert!(!bytes.windows(secret.len()).any(|w| w == secret));
    };
    absent(pdf);
    for object in doc.objects.values() {
        if let Object::Stream(stream) = object {
            absent(&stream.content);
            if let Ok(plain) = stream.decompressed_content() {
                absent(&plain);
            }
        }
    }
}

fn check(name: &str, f: &mut Fixture, accepted: bool) -> Vec<u8> {
    let region = TextRegion {
        id: "r".into(),
        page: 0,
        x: 95.,
        y: 695.,
        width: 50.,
        height: 20.,
    };
    let input = f.bytes();
    let result = redact_text_regions(&input, &[region]).unwrap();
    let expected = if accepted {
        PageRedactionStatus::Redacted
    } else {
        PageRedactionStatus::NeedsRaster
    };
    assert_eq!(result.pages[0].status, expected, "{name}: {result:?}");
    if accepted {
        assert_no_secret(&result.output, b"Secreto");
        assert!(Document::load_mem(&result.output)
            .unwrap()
            .extract_text(&[1])
            .unwrap()
            .contains("Publico"));
    } else {
        assert_eq!(result.output, input, "{name}");
    }
    result.output
}

fn with_resource(ops: &str, kind: &str, name: &str, value: Object) -> Fixture {
    let mut f = Fixture::new();
    let page = f.text_page(format!("{TEXT}{ops}").as_bytes());
    let id = f.doc.add_object(value);
    let mut entries = Dictionary::new();
    entries.set(name, id);
    f.doc
        .get_dictionary_mut(page)
        .unwrap()
        .get_mut(b"Resources")
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set(kind, entries);
    f
}

#[test]
fn shapes_that_cross_or_surround_the_region_are_accepted() {
    for ops in [
        "0.9 g 50 680 300 60 re f",
        "50 705 m 300 705 l S",
        "120 600 m 120 780 l S",
        "50 704 300 .5 re f",
        "80 680 90 60 re 81 681 88 58 re f*",
        // Esquinas redondeadas lejos de la región.
        "88 680 m 162 680 l 170 680 170 680 170 688 c 170 740 l 80 740 l 80 688 l 80 680 80 680 88 680 c b",
        "q 50 703 300 5 re W n 0 0 612 792 re f Q",
        "q 100 698 9 12 re W n Q 50 680 300 60 re f",
    ] {
        let mut f = Fixture::new();
        f.text_page(format!("{TEXT}{ops}").as_bytes());
        check(ops, &mut f, true);
    }
}

#[test]
fn shapes_with_information_only_inside_the_region_are_rejected() {
    for ops in [
        "95 695 50 20 re f",
        "50 705 m 120 705 l S",
        "50 705 m 120 705 l 120 600 l S",
        "94.5 705 m 145.5 705 l S",
        "50 650 m 200 760 l S",
        "100 700 m 100 712 l 106 700 m 106 712 l S",
        "97 697 2 16 re 101 697 2 16 re 107 697 2 16 re f",
        "[3 2 9 1] 0 d 50 705 m 300 705 l S",
        // La forma la da el recorte, no el relleno.
        "q 100 698 9 12 re W n 0 0 612 792 re f Q",
        "q 97 697 2 16 re 101 697 2 16 re W n 0 0 612 792 re f Q",
        "q 100 698 m 104 712 l 108 698 l W n 0 0 612 792 re f Q",
        "q BT 7 Tr /F1 12 Tf 300 600 Td (abc) Tj ET 0 0 612 792 re f Q",
        // Un relleno posterior tapa lo que asoma y deja una ventana en la región.
        "110 600 2 190 re f 1 g 50 715 200 80 re 50 600 200 95 re f",
        "110 600 2 190 re f 1 G 80 w 50 756 m 250 756 l S",
        // Lo mismo, dentro de un path o con un fondo previo del mismo color.
        "110 600 2 190 re 50 715 200 80 re 50 600 200 95 re f",
        "50 715 200 80 re 50 600 200 95 re f 110 600 2 190 re f",
        // El recorte esconde la parte que debería asomar.
        "q 100 600 30 190 re W n 50 705 m 300 705 l S Q",
        "q 50 703 300 5 re W n 120 600 300 190 re f Q",
    ] {
        let mut f = Fixture::new();
        f.text_page(format!("{TEXT}{ops}").as_bytes());
        check(ops, &mut f, false);
    }
}

#[test]
fn a_bar_that_ends_under_another_region_is_rejected() {
    let mut f = Fixture::new();
    f.text_page(format!("{TEXT}120 660 2 80 re f").as_bytes());
    let input = f.bytes();
    let region = |y| TextRegion {
        id: "r".into(),
        page: 0,
        x: 95.,
        y,
        width: 50.,
        height: 20.,
    };
    let status =
        |regions: &[TextRegion]| redact_text_regions(&input, regions).unwrap().pages[0].status;
    assert_eq!(status(&[region(695.)]), PageRedactionStatus::Redacted);
    assert_eq!(
        status(&[region(695.), region(650.)]),
        PageRedactionStatus::NeedsRaster
    );
}

fn image(f: &mut Fixture) -> ObjectId {
    f.doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Image", "Width" => 1, "Height" => 1,
            "BitsPerComponent" => 8, "ColorSpace" => "DeviceGray"
        },
        vec![0],
    ))
}

fn with_form(page_ops: &str, form_ops: &str, extra: Vec<(&str, Object)>) -> Fixture {
    let mut dict = dictionary! {
        "Type" => "XObject", "Subtype" => "Form",
        "BBox" => vec![300.into(), 300.into(), 400.into(), 400.into()],
        "Resources" => Fixture::default_resources()
    };
    for (key, value) in extra {
        dict.set(key, value);
    }
    let form = Stream::new(dict, form_ops.as_bytes().to_vec());
    let mut f = with_resource(page_ops, "XObject", "Fm", Object::Stream(form));
    let im = image(&mut f);
    for object in f.doc.objects.values_mut() {
        if let Object::Stream(s) = object {
            if let Ok(Object::Dictionary(resources)) = s.dict.get_mut(b"Resources") {
                resources.set("XObject", dictionary! { "Im" => im });
            }
        }
    }
    f
}

#[test]
fn forms_without_text_away_from_the_region_are_accepted() {
    check(
        "imagen fuera",
        &mut with_form("/Fm Do", "q 50 0 0 50 320 320 cm /Im Do Q", vec![]),
        true,
    );
    check(
        "trazo fuera",
        &mut with_form("/Fm Do", "310 310 m 390 310 l S", vec![]),
        true,
    );
}

#[test]
fn forms_cannot_hide_a_copy_behind_their_bbox_or_dictionary() {
    let matrix = vec![
        1.into(),
        0.into(),
        0.into(),
        1.into(),
        100.into(),
        695.into(),
    ];
    let secret = || Object::string_literal("Secreto");
    for (name, page_ops, form_ops, extra) in [
        (
            "imagen recortada",
            "/Fm Do",
            "q 600 0 0 780 0 0 cm /Im Do Q",
            vec![],
        ),
        ("trazo recortado", "/Fm Do", "100 700 m 105 712 l S", vec![]),
        (
            "matriz propia",
            "/Fm Do",
            "q 20 0 0 20 0 0 cm /Im Do Q",
            vec![("Matrix", matrix.into())],
        ),
        (
            "matriz de la página",
            "q 1 0 0 1 100 695 cm /Fm Do Q",
            "q 9 0 0 9 0 0 cm /Im Do Q",
            vec![],
        ),
        (
            "grosor heredado",
            "400 w /Fm Do",
            "310 600 m 390 600 l S",
            vec![],
        ),
        (
            "ActualText",
            "/Fm Do",
            "/Span <</ActualText (Secreto)>> BDC EMC",
            vec![],
        ),
        (
            "PieceInfo",
            "/Fm Do",
            "",
            vec![("PieceInfo", dictionary! { "X" => secret() }.into())],
        ),
        ("a sí mismo", "/Fm Do", "/Fm Do", vec![]),
    ] {
        check(name, &mut with_form(page_ops, form_ops, extra), false);
    }
    // El texto de un Form se censura como el de la página, aunque su BBox lo recorte.
    let output = check(
        "texto recortado",
        &mut with_form("/Fm Do", TEXT, vec![]),
        true,
    );
    assert_no_secret(&output, b"BBox");
    let outside = "BT /F1 9 Tf 320 320 Td (Visible) Tj ET";
    let output = check(
        "texto fuera",
        &mut with_form("/Fm Do", outside, vec![]),
        true,
    );
    let text = Document::load_mem(&output).unwrap().extract_text(&[1]);
    assert!(text.unwrap().contains("Visible"));
    // Al volcarlo no puede quedar una copia en lo que no se dibuja.
    let marks = |ops: &str| format!("{ops} {TEXT}");
    for (name, ops, extra) in [
        (
            "PieceInfo con texto",
            TEXT.to_string(),
            vec![("PieceInfo", dictionary! { "X" => secret() }.into())],
        ),
        ("Name", TEXT.to_string(), vec![("Name", secret())]),
        ("comentario", marks("% Secreto\n"), vec![]),
        ("etiqueta", marks("/Secreto BMC EMC"), vec![]),
        ("punto marcado", marks("/Secreto MP"), vec![]),
        (
            "ActualText en línea",
            marks("/Span <</ActualText (Secreto)>> BDC EMC"),
            vec![],
        ),
        ("operandos de más", marks("(Secreto) q Q"), vec![]),
    ] {
        let mut f = with_form("/Fm Do", &ops, extra);
        let input = f.bytes();
        let region = TextRegion {
            id: "r".into(),
            page: 0,
            x: 95.,
            y: 695.,
            width: 50.,
            height: 20.,
        };
        let result = redact_text_regions(&input, &[region]).unwrap();
        // Rechazar también vale; aceptar con una copia, no.
        if result.pages[0].status == PageRedactionStatus::Redacted {
            assert_no_secret(&result.output, b"Secreto");
        } else {
            assert_eq!(result.output, input, "{name}");
        }
    }
    // Un Form que se dibuja a sí mismo termina en rechazo, no en un bucle.
    let mut f = with_form("/Fm Do", "/Im Do", vec![]);
    let form = *f
        .doc
        .objects
        .iter()
        .find(|(_, o)| matches!(o, Object::Stream(s) if s.dict.has(b"BBox")))
        .unwrap()
        .0;
    let stream = f.doc.get_object_mut(form).unwrap().as_stream_mut().unwrap();
    stream.dict.set(
        "Resources",
        dictionary! { "XObject" => dictionary! { "Im" => form } },
    );
    check("ciclo", &mut f, false);
}

const INLINE: &str = "BI /W 4 /H 1 /BPC 8 /CS /G ID a EI EI";

#[test]
fn inline_images_away_from_the_region_keep_their_exact_data() {
    let mut f = Fixture::new();
    f.text_page(
        format!("q 40 0 0 40 300 300 cm {INLINE} Q {TEXT}q 9 0 0 9 400 300 cm {INLINE} Q")
            .as_bytes(),
    );
    let output = check("inline fuera", &mut f, true);
    let expected = b"BI /W 4 /H 1 /BPC 8 /CS /G ID a EI\nEI";
    let found = output
        .windows(expected.len())
        .filter(|w| w == expected)
        .count();
    assert_eq!(found, 2);
}

#[test]
fn inline_images_in_the_region_or_forged_marks_are_rejected() {
    for ops in [
        format!("q 40 0 0 9 100 700 cm {INLINE} Q"),
        format!("q 9 0 0 9 300 300 cm {INLINE} Q q 40 0 0 9 100 700 cm {INLINE} Q"),
        format!("/GemaInline MP q 9 0 0 9 300 300 cm {INLINE} Q"),
        format!("/Gema#49nline MP q 9 0 0 9 300 300 cm {INLINE} Q"),
    ] {
        let mut f = Fixture::new();
        f.text_page(format!("{TEXT}{ops}").as_bytes());
        check(&ops, &mut f, false);
    }
}

#[test]
fn marked_content_keeps_no_other_copy_of_the_text() {
    for ops in [
        "/Secreto MP",
        "/Secreto BMC EMC",
        "/Secreto <</MCID 0>> BDC EMC",
        "/Artifact <</Type /Secreto /Subtype /Secreto>> BDC EMC",
        "%Secreto\n",
        "/Span <</MCID 0 /ActualText (Secreto)>> BDC EMC",
        "/Span <</Alt (Secreto) /E (Secreto)>> BDC EMC",
        "/Artifact <</Type /Pagination /Contents (Secreto)>> BDC EMC",
        "/Span <</X <</ActualText (Secreto)>> >> BDC EMC",
    ] {
        let mut f = Fixture::new();
        f.text_page(format!("{TEXT}{ops}").as_bytes());
        check(ops, &mut f, true);
    }
    // /Properties puede ser de varias páginas: no se reescribe, se rechaza.
    for key in ["ActualText", "Contents"] {
        let properties = dictionary! { key => Object::string_literal("Secreto") };
        check(
            key,
            &mut with_resource("/Span /P BDC EMC", "Properties", "P", properties.into()),
            false,
        );
    }
    let tagged = dictionary! { "MCID" => 0 };
    check(
        "sólo MCID",
        &mut with_resource("/P /P BDC EMC", "Properties", "P", tagged.into()),
        true,
    );
}

#[test]
fn transfer_functions_are_accepted_only_by_name() {
    let identity = dictionary! { "TR" => "Identity", "TR2" => "Default", "AIS" => false };
    let function = dictionary! { "TR" => dictionary! { "FunctionType" => 2, "N" => 1 } };
    for (state, accepted) in [(identity, true), (function, false)] {
        check(
            "gs",
            &mut with_resource("/G gs", "ExtGState", "G", state.into()),
            accepted,
        );
    }
}

/// `Pu Secreto` con una fuente CID cuyo espacio invade la región por el margen
/// de tinta. `space` es lo que `/ToUnicode` hace extraer para ese código.
fn touching_space(space: Option<&str>) -> Fixture {
    let mut f = Fixture::new();
    let page = f.text_page(b"BT /F1 12 Tf 72.7 700 Td <000A000B00030004000500060007000500080009> Tj ET BT /F0 12 Tf 200 700 Td (Publico) Tj ET");
    let space = space.map_or(String::new(), |s| {
        format!("1 beginbfchar <0003> <{s}> endbfchar")
    });
    let unicode = f.content_stream(dictionary! {}, space.as_bytes());
    let widths: Vec<Object> = [800, 667, 556, 500, 333, 278, 556, 667, 556]
        .map(Object::Integer)
        .to_vec();
    let descendant = f.doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "CIDFontType2", "BaseFont" => "X",
        "W" => vec![3.into(), widths.into()],
        "FontDescriptor" => dictionary! { "Ascent" => 905, "Descent" => -212 }
    });
    f.doc.get_dictionary_mut(page).unwrap().set(
        "Resources",
        dictionary! { "Font" => dictionary! {
            "F0" => Fixture::helvetica(),
            "F1" => dictionary! {
                "Type" => "Font", "Subtype" => "Type0", "BaseFont" => "X",
                "Encoding" => "Identity-H", "ToUnicode" => unicode,
                "DescendantFonts" => vec![Object::Reference(descendant)]
            }
        } },
    );
    f
}

#[test]
fn a_neighbouring_space_is_removed_only_when_it_extracts_as_a_space() {
    let output = check("espacio", &mut touching_space(Some("0020")), true);
    let doc = Document::load_mem(&output).unwrap();
    let page = doc.get_pages()[&1];
    let content = doc.get_page_content(page).unwrap();
    let hex = String::from_utf8_lossy(&content).to_lowercase();
    assert!(!content.windows(4).any(|w| w == [0, 4, 0, 5]) && !hex.contains("00040005"));
    check("nbsp", &mut touching_space(Some("00A0")), true);
    check("letra", &mut touching_space(Some("0058")), false);
    check(
        "espacio y letra",
        &mut touching_space(Some("00200058")),
        false,
    );
    check("sin dato", &mut touching_space(None), false);
}

#[test]
fn a_path_with_too_many_crossings_is_rejected_quickly() {
    let content = format!("{} f", "50 600 200 180 re 110 600 2 190 re ".repeat(50_000));
    let start = std::time::Instant::now();
    let mut f = Fixture::new();
    f.text_page(format!("{TEXT}{content}").as_bytes());
    check("demasiadas piezas", &mut f, false);
    assert!(start.elapsed().as_secs() < 20);
}

#[test]
fn inline_image_dictionaries_and_leftover_data_cannot_carry_a_copy() {
    let flate = |data: &[u8]| {
        let mut stream = Stream::new(Dictionary::new(), data.repeat(40));
        stream.compress().unwrap();
        assert!(stream.dict.has(b"Filter"));
        stream.content
    };
    let image = |header: &str, data: &[u8], tail: &str| {
        let mut ops = format!("{TEXT}q 9 0 0 9 300 300 cm BI {header} ID ").into_bytes();
        ops.extend(data);
        ops.extend(format!("{tail} EI Q").bytes());
        ops
    };
    let gray = "/W 1 /H 1 /BPC 8 /CS /G";
    let filtered = "/W 7 /H 40 /BPC 8 /CS /G /F /Fl";
    for (name, ops, accepted) in [
        (
            "comentario en la cabecera",
            image(&format!("{gray} %Secreto\n"), b"a", ""),
            true,
        ),
        (
            "comentario tras los datos",
            image(gray, b"a", "\n%Secreto\n"),
            true,
        ),
        (
            "Flate exacto",
            image(filtered, &flate(b"abcdefg"), ""),
            true,
        ),
        (
            "clave ajena",
            image(&format!("{gray} /X (Secreto)"), b"a", ""),
            false,
        ),
        (
            "intento ajeno",
            image(&format!("{gray} /Intent /Secreto"), b"a", ""),
            false,
        ),
        (
            "datos de más tras descomprimir",
            image("/W 7 /H 39 /BPC 8 /CS /G /F /Fl", &flate(b"Secreto"), ""),
            false,
        ),
    ] {
        let mut f = Fixture::new();
        f.text_page(&ops);
        check(name, &mut f, accepted);
    }
}

#[test]
fn an_image_that_hides_where_a_line_sticks_out_is_rejected() {
    let left = "q 8 0 0 20 85 695 cm /Im Do Q ";
    let right = "q 20 0 0 20 147 695 cm /Im Do Q ";
    let far = "q 20 0 0 20 200 695 cm /Im Do Q ";
    let line = "50 705 m 300 705 l S ";
    for (ops, accepted) in [
        (format!("{line}{left}{right}"), false),
        (format!("{left}{right}{line}"), false),
        (format!("{line}{far}"), true),
        (format!("{left}{right}"), true),
        (
            format!("{line}q 8 0 0 20 85 695 cm BI /W 1 /H 1 /BPC 8 /CS /G ID a EI Q"),
            false,
        ),
    ] {
        let mut f = with_resource(&ops, "XObject", "Unused", Object::Null);
        let im = image(&mut f);
        let page = f.page_ids[0];
        f.doc
            .get_dictionary_mut(page)
            .unwrap()
            .get_mut(b"Resources")
            .unwrap()
            .as_dict_mut()
            .unwrap()
            .set("XObject", dictionary! { "Im" => im });
        check(&ops, &mut f, accepted);
    }
}

fn secret() -> Object {
    Object::string_literal("Secreto")
}

fn name(value: &str) -> Object {
    Object::Name(value.as_bytes().to_vec())
}

#[test]
fn accepted_forms_are_rebuilt_without_foreign_data() {
    let line = "310 310 m 390 310 l S";
    for (case, ops, extra) in [
        ("comentario", format!("%Secreto\n{line}"), vec![]),
        ("Name", line.into(), vec![("Name", name("Secreto"))]),
        (
            "etiqueta",
            format!("/Secreto BMC {line} EMC /Secreto MP"),
            vec![],
        ),
        (
            "Group",
            line.into(),
            vec![(
                "Group",
                dictionary! { "S" => "Transparency", "K" => false, "X" => secret() }.into(),
            )],
        ),
        (
            "recursos sin usar",
            line.into(),
            vec![(
                "Resources",
                dictionary! {
                    "Properties" => dictionary! { "P" => dictionary! { "ActualText" => secret() } },
                    "Font" => dictionary! { "Secreto" => Fixture::helvetica() },
                    "X" => secret()
                }
                .into(),
            )],
        ),
    ] {
        check(case, &mut with_form("/Fm Do", &ops, extra), true);
    }
    // El nombre de un recurso usado dentro del Form.
    let mut f = with_form("/Fm Do", "/Secreto gs 310 310 m 390 310 l S", vec![]);
    for object in f.doc.objects.values_mut() {
        if let Object::Stream(s) = object {
            if let Ok(Object::Dictionary(resources)) = s.dict.get_mut(b"Resources") {
                resources.set(
                    "ExtGState",
                    dictionary! { "Secreto" => dictionary! { "LW" => 1 } },
                );
            }
        }
    }
    check("nombre en gs", &mut f, true);
    check(
        "función en Form",
        &mut with_form("/Fm Do", "(Secreto) x 310 310 m 390 310 l S", vec![]),
        false,
    );
}

fn tint(program: &str) -> Object {
    Stream::new(
        dictionary! {
            "FunctionType" => 4, "Domain" => vec![0.into(), 1.into()],
            "Range" => vec![0.into(), 1.into()]
        },
        program.as_bytes().to_vec(),
    )
    .into()
}

#[test]
fn page_resources_keep_only_what_is_used_under_new_names() {
    let fill = "300 300 9 9 re f";
    let calrgb =
        dictionary! { "WhitePoint" => vec![1.into(), 1.into(), 1.into()], "X" => secret() };
    let icc = |f: &mut Fixture| {
        f.doc.add_object(Stream::new(
            dictionary! { "N" => 3, "X" => secret() },
            vec![0],
        ))
    };
    for (kind, ops, value, accepted) in [
        (
            "ExtGState",
            "/Secreto gs",
            dictionary! { "LW" => 1 }.into(),
            true,
        ),
        (
            "ExtGState",
            "",
            dictionary! { "LW" => 1, "X" => secret() }.into(),
            true,
        ),
        ("Font", "", Fixture::helvetica().into(), true),
        ("Shading", "", dictionary! { "X" => secret() }.into(), true),
        ("ProcSet", "", secret(), true),
        ("Properties", "", dictionary! { "MCID" => 0 }.into(), true),
        // Sin usar, pero otra página podría conservar el diccionario.
        (
            "Properties",
            "",
            dictionary! { "ActualText" => secret() }.into(),
            false,
        ),
        (
            "ColorSpace",
            "",
            vec![name("CalRGB"), calrgb.into()].into(),
            true,
        ),
        ("ColorSpace", "/Secreto cs 0 sc", name("DeviceGray"), true),
        ("ColorSpace", "/Secreto cs 0 sc", tint("{}"), false),
    ] {
        let mut f = with_resource(&format!("q {ops} {fill} Q"), kind, "Secreto", Object::Null);
        let page = f.page_ids[0];
        let resources = f.doc.get_dictionary_mut(page).unwrap();
        let resources = resources.get_mut(b"Resources").unwrap();
        let resources = resources.as_dict_mut().unwrap();
        resources.set(kind, dictionary! { "Secreto" => value });
        if kind == "Font" {
            resources.set(
                kind,
                dictionary! { "F1" => Fixture::helvetica(), "Secreto" => Fixture::helvetica() },
            );
        }
        check(&format!("{kind} {ops}"), &mut f, accepted);
    }
    for (colorant, program, accepted) in [
        ("Black", "{ 1 exch sub }", true),
        ("Secreto", "{ 1 exch sub }", false),
        ("Black", "{ 1 exch sub } %Secreto", false),
        ("Black", "{ 1 exch sub Secreto }", false),
    ] {
        let mut f = with_resource("", "X", "X", Object::Null);
        let function = f.doc.add_object(tint(program));
        let space = vec![
            name("Separation"),
            name(colorant),
            name("DeviceGray"),
            function.into(),
        ];
        let page = f.page_ids[0];
        let id = f.content_stream(
            Dictionary::new(),
            format!("{TEXT}q /CS cs 1 scn {fill} Q").as_bytes(),
        );
        let page = f.doc.get_dictionary_mut(page).unwrap();
        page.set("Contents", id);
        let resources = page.get_mut(b"Resources").unwrap().as_dict_mut().unwrap();
        resources.set("ColorSpace", dictionary! { "CS" => space });
        check(&format!("{colorant} {program}"), &mut f, accepted);
    }
    // El perfil sigue; su clave ajena, no.
    let mut f = with_resource(
        &format!("q /CS cs 0 0 0 sc {fill} Q"),
        "X",
        "X",
        Object::Null,
    );
    let profile = icc(&mut f);
    let page = f.page_ids[0];
    let page = f.doc.get_dictionary_mut(page).unwrap();
    let resources = page.get_mut(b"Resources").unwrap().as_dict_mut().unwrap();
    resources.set(
        "ColorSpace",
        dictionary! { "CS" => vec![name("ICCBased"), profile.into()] },
    );
    check("ICC", &mut f, true);
}

#[test]
fn tiling_patterns_cannot_carry_text() {
    for (ops, accepted) in [
        ("0 0 1 1 re f", true),
        ("%Secreto\n0 0 1 1 re f", true),
        ("BT /F1 1 Tf (Secreto) Tj ET", false),
        ("/Span <</ActualText (Secreto)>> BDC EMC", false),
    ] {
        let pattern = Stream::new(
            dictionary! {
                "PatternType" => 1, "PaintType" => 1, "TilingType" => 1, "XStep" => 1,
                "YStep" => 1, "BBox" => vec![0.into(), 0.into(), 1.into(), 1.into()],
                "Resources" => Fixture::default_resources(), "X" => secret()
            },
            ops.as_bytes().to_vec(),
        );
        let page_ops = "q /Pattern cs /P scn 300 300 9 9 re f Q";
        check(
            ops,
            &mut with_resource(page_ops, "Pattern", "P", pattern.into()),
            accepted,
        );
    }
}

#[test]
fn page_font_and_structure_dictionaries_keep_only_known_keys() {
    let mut f = Fixture::new();
    let page = f.text_page(TEXT.as_bytes());
    let mut font = Fixture::helvetica();
    font.set("Name", "Secreto");
    font.set("X", secret());
    let element = f.doc.add_object(dictionary! {
        "Type" => "StructElem", "S" => "P", "Pg" => page, "K" => 0, "X" => secret(),
        "A" => dictionary! { "O" => "Table", "Summary" => secret(), "ColSpan" => 2 }
    });
    let root = f
        .doc
        .add_object(dictionary! { "Type" => "StructTreeRoot", "K" => element });
    let catalog = f.catalog_id;
    f.doc
        .get_dictionary_mut(catalog)
        .unwrap()
        .set("StructTreeRoot", root);
    let dict = f.doc.get_dictionary_mut(page).unwrap();
    dict.set("X", secret());
    dict.set("Tabs", "Secreto");
    dict.set("Trans", dictionary! { "X" => secret() });
    dict.set(
        "Resources",
        dictionary! { "Font" => dictionary! { "F1" => font } },
    );
    let output = check("claves ajenas", &mut f, true);
    let doc = Document::load_mem(&output).unwrap();
    let element = doc.get_dictionary(element).unwrap();
    assert!(element.has(b"Pg") && element.has(b"K"));
    let kept = element.get(b"A").unwrap().as_dict().unwrap();
    assert_eq!(kept.get(b"ColSpan").unwrap().as_i64().unwrap(), 2);
}

#[test]
fn a_word_mapped_to_a_single_glyph_is_rejected() {
    for (target, accepted) in [
        ("005300650063", true),
        ("005300650063007200650074006F", false),
    ] {
        let mut f = Fixture::new();
        let page = f.text_page(TEXT.as_bytes());
        let map = f.doc.add_object(Stream::new(
            Dictionary::new(),
            format!(
                "%Secreto\n1 beginbfchar <53> <{target}> endbfchar \
                 1 beginbfrange <00000000> <FFFFFFFF> <0041> endbfrange"
            )
            .into_bytes(),
        ));
        let mut font = Fixture::helvetica();
        font.set("ToUnicode", map);
        f.doc.get_dictionary_mut(page).unwrap().set(
            "Resources",
            dictionary! { "Font" => dictionary! { "F1" => font } },
        );
        let input = f.bytes();
        let region = TextRegion {
            id: "r".into(),
            page: 0,
            x: 95.,
            y: 695.,
            width: 50.,
            height: 20.,
        };
        let result = redact_text_regions(&input, &[region]).unwrap();
        assert_eq!(
            result.pages[0].status == PageRedactionStatus::Redacted,
            accepted,
            "{target}"
        );
        if accepted {
            assert_no_secret(&result.output, b"Secreto");
        }
    }
}

#[test]
fn inherited_resources_nobody_else_uses_do_not_stay_in_the_tree() {
    let mut f = Fixture::new();
    let page = f.text_page(TEXT.as_bytes());
    f.doc.get_dictionary_mut(page).unwrap().remove(b"Resources");
    f.set_pages(
        "Resources",
        dictionary! { "Font" => dictionary! {
            "F1" => Fixture::helvetica(), "Secreto" => Fixture::helvetica()
        } },
    );
    check("heredados", &mut f, true);
}
