//! Fixtures generados: ninguna entrada del corpus real.
#[path = "../src/raster_rebuild.rs"]
mod raster_rebuild;

use flate2::{write::ZlibEncoder, Compression};
use gema_compress::{compress, CompressOptions, Profile};
use lopdf::{content::Content, dictionary, Dictionary, Document, Object, ObjectId, Stream};
use std::io::Write;

fn zlib(raw: &[u8]) -> Vec<u8> {
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::best());
    enc.write_all(raw).unwrap();
    enc.finish().unwrap()
}
fn pad(raw: &mut Vec<u8>) {
    // Umbral de detección sin alterar la pintura ni multiplicar elementos.
    if raw.len() < 262_144 {
        raw.extend_from_slice(b"\n%");
        raw.resize(262_144, b' ');
        raw.push(b'\n');
    }
}
struct Fixture {
    doc: Document,
    form: ObjectId,
    page: ObjectId,
    content: ObjectId,
    width: usize,
    height: usize,
    expected: Vec<u8>,
}
fn fixture(
    raw: Vec<u8>,
    resources: Dictionary,
    width: usize,
    height: usize,
    expected: Vec<u8>,
) -> Fixture {
    let mut doc = Document::with_version("1.5");
    let pages = doc.new_object_id();
    let form = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Form", "FormType" => 1,
            "BBox" => vec![0.into(),0.into(),(width as i64).into(),(height as i64).into()],
            "Resources" => resources,
            "Filter" => "FlateDecode",
        },
        zlib(&raw),
    ));
    let content = doc.add_object(Stream::new(
        Dictionary::new(),
        b"q .25 0 0 .25 0 0 cm /Scan Do Q".to_vec(),
    ));
    let page = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages, "Contents" => content,
        "MediaBox" => vec![0.into(),0.into(),300.into(),400.into()],
        "Resources" => dictionary! { "XObject" => dictionary! { "Scan" => form } },
    });
    doc.objects.insert(
        pages,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1,
        }),
    );
    let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    doc.trailer.set("Root", root);
    Fixture {
        doc,
        form,
        page,
        content,
        width,
        height,
        expected,
    }
}
fn gradient() -> Fixture {
    let (w, h) = (96, 320);
    let mut raw = b"/Figure <</MCID 0 /Note (ignore \\( re f BI) /Hex <4249>>> BDC\n".to_vec();
    let mut expected = vec![0; w * h * 3];
    for x in 0..w {
        let mut y = 0;
        while y < h {
            let rh = (1 + (x + y) % 5).min(h - y);
            // Degradado de tres canales independientes: tono continuo con
            // suficiente variedad para la clasificación Photo del pipeline.
            let (fx, fy) = (x as f64, y as f64);
            let rgb = [
                ((fx * 0.09).sin() * 0.5 * 255. + 127.5) as u8,
                ((fy * 0.07 + fx * 0.013).cos() * 0.5 * 255. + 127.5) as u8,
                (((fx + fy) * 0.05).sin() * 0.5 * 255. + 127.5) as u8,
            ];
            raw.extend_from_slice(
                format!(
                    "{:.9} {:.9} {:.9} rg {x} {y} 1 {rh} re f\n",
                    rgb[0] as f64 / 255.,
                    rgb[1] as f64 / 255.,
                    rgb[2] as f64 / 255.
                )
                .as_bytes(),
            );
            for yy in y..y + rh {
                let at = ((h - 1 - yy) * w + x) * 3;
                expected[at..at + 3].copy_from_slice(&rgb);
            }
            y += rh;
        }
    }
    raw.extend_from_slice(b"EMC\n");
    pad(&mut raw);
    fixture(raw, Dictionary::new(), w, h, expected)
}
fn stream(doc: &Document, id: ObjectId) -> &Stream {
    doc.get_object(id).unwrap().as_stream().unwrap()
}
fn raw(f: &Fixture) -> Vec<u8> {
    stream(&f.doc, f.form).decompressed_content().unwrap()
}
fn raster(f: &Fixture) -> (ObjectId, &Stream) {
    let content = Content::decode(&raw(f)).unwrap();
    let names: Vec<_> = content
        .operations
        .iter()
        .filter(|op| op.operator == "Do")
        .collect();
    assert_eq!(names.len(), 1, "una sola pintura de imagen");
    let resources = stream(&f.doc, f.form)
        .dict
        .get(b"Resources")
        .unwrap()
        .as_dict()
        .unwrap();
    let xobjects = resources.get(b"XObject").unwrap().as_dict().unwrap();
    let id = xobjects
        .get(names[0].operands[0].as_name().unwrap())
        .unwrap()
        .as_reference()
        .unwrap();
    (id, stream(&f.doc, id))
}
fn assert_pixels(f: &Fixture) {
    let (_, image) = raster(f);
    assert_eq!(
        image.dict.get(b"Width").unwrap().as_i64().unwrap(),
        f.width as i64
    );
    assert_eq!(
        image.dict.get(b"Height").unwrap().as_i64().unwrap(),
        f.height as i64
    );
    assert_eq!(image.decompressed_content().unwrap(), f.expected);
}

#[test]
fn rect_gradient_is_pixel_identical() {
    let mut f = gradient();
    let stats = raster_rebuild::rebuild_banded_rasters(&mut f.doc);
    assert_eq!(stats.images, 1);
    assert!(stats.paints >= 256);
    assert_pixels(&f);
    let (id, image) = raster(&f);
    assert!(!image.dict.has(b"SMask"));
    assert_eq!(stats.dpi.get(&id), Some(&288.));
    // La pasada es idempotente y conserva marcas de contenido.
    let before = stream(&f.doc, f.form).content.clone();
    assert_eq!(raster_rebuild::rebuild_banded_rasters(&mut f.doc).images, 0);
    assert_eq!(stream(&f.doc, f.form).content, before);
    assert!(Content::decode(&raw(&f))
        .unwrap()
        .operations
        .iter()
        .any(|op| op.operator == "BDC"));
    check_inherited_resources_and_shared_contents();
    let mut f = gradient();
    f.doc
        .get_object_mut(f.form)
        .unwrap()
        .as_stream_mut()
        .unwrap()
        .dict
        .set(
            "Matrix",
            vec![
                Object::Real(0.5),
                0.into(),
                0.into(),
                Object::Real(0.5),
                0.into(),
                0.into(),
            ],
        );
    let outer = f.doc.add_object(Stream::new(dictionary! {
        "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(),0.into(),500.into(),500.into()],
        "Matrix" => vec![2.into(),0.into(),0.into(),2.into(),0.into(),0.into()],
        "Resources" => dictionary! { "XObject" => dictionary! { "Inner" => f.form } },
    },b"/Inner Do".to_vec()));
    f.doc
        .get_object_mut(f.page)
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set(
            "Resources",
            dictionary! { "XObject" => dictionary! { "Scan" => outer } },
        );
    f.doc
        .get_object_mut(f.content)
        .unwrap()
        .as_stream_mut()
        .unwrap()
        .set_plain_content(
            b"q .25 0 0 .25 0 0 cm /Scan Do Q q .5 0 0 .5 0 0 cm /Scan Do Q".to_vec(),
        );
    let stats = raster_rebuild::rebuild_banded_rasters(&mut f.doc);
    let (id, _) = raster(&f);
    assert_eq!(
        stats.dpi.get(&id),
        Some(&144.),
        "matrices de forms anidados y mínimo entre usos"
    );
}

fn check_inherited_resources_and_shared_contents() {
    let mut f = gradient();
    let bytes = raw(&f);
    let a = f
        .doc
        .add_object(Stream::new(Dictionary::new(), bytes.clone()));
    let b = f.doc.add_object(Stream::new(Dictionary::new(), bytes));
    let dummy = f.doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Image", "Width" => 1,"Height" => 1,
            "BitsPerComponent" => 8,"ColorSpace" => "DeviceGray",
        },
        vec![0],
    ));
    let shared = dictionary! { "XObject" => dictionary! { "GemaRb0" => dummy } };
    let shared_id = f.doc.add_object(shared.clone());
    let parent = f
        .doc
        .get_dictionary(f.page)
        .unwrap()
        .get(b"Parent")
        .unwrap()
        .as_reference()
        .unwrap();
    let mut page = f.doc.get_dictionary(f.page).unwrap().clone();
    page.remove(b"Resources");
    page.set("Contents", a);
    let second = f.doc.add_object(page.clone());
    page.set("Contents", vec![a.into(), b.into()]);
    *f.doc.get_object_mut(f.page).unwrap() = Object::Dictionary(page);
    let pages = f.doc.get_object_mut(parent).unwrap().as_dict_mut().unwrap();
    pages.set("Resources", shared_id);
    pages.set("Kids", vec![f.page.into(), second.into()]);
    pages.set("Count", 2);
    let stats = raster_rebuild::rebuild_banded_rasters(&mut f.doc);
    assert_eq!(
        stats.images, 2,
        "un stream compartido sólo se reconstruye una vez"
    );
    assert_eq!(
        f.doc.get_dictionary(shared_id).unwrap(),
        &shared,
        "recursos heredados sin mutar"
    );
    for page in [f.page, second] {
        let own = f
            .doc
            .get_dictionary(page)
            .unwrap()
            .get(b"Resources")
            .unwrap()
            .as_dict()
            .unwrap();
        let names = own.get(b"XObject").unwrap().as_dict().unwrap();
        for id in f.doc.get_page_contents(page) {
            let ops = Content::decode(&stream(&f.doc, id).decompressed_content().unwrap()).unwrap();
            for op in ops.operations.iter().filter(|op| op.operator == "Do") {
                let name = op.operands[0].as_name().unwrap();
                assert_ne!(name, b"GemaRb0", "evita la colisión heredada");
                assert!(
                    names.has(name),
                    "los Contents anteriores conservan sus recursos"
                );
            }
        }
    }
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let p = a as i32 + b as i32 - c as i32;
    let (pa, pb, pc) = (
        (p - a as i32).abs(),
        (p - b as i32).abs(),
        (p - c as i32).abs(),
    );
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}
fn png_predict(pixels: &[u8], w: usize, h: usize, channels: usize, filter: u8) -> Vec<u8> {
    let row = w * channels;
    let mut out = Vec::new();
    for y in 0..h {
        out.push(filter);
        for x in 0..row {
            let i = y * row + x;
            let a = if x >= channels {
                pixels[i - channels]
            } else {
                0
            };
            let b = if y > 0 { pixels[i - row] } else { 0 };
            let c = if y > 0 && x >= channels {
                pixels[i - row - channels]
            } else {
                0
            };
            let p = match filter {
                0 => 0,
                1 => a,
                2 => b,
                3 => ((a as u16 + b as u16) / 2) as u8,
                _ => paeth(a, b, c),
            };
            out.push(pixels[i].wrapping_sub(p));
        }
    }
    out
}
#[test]
fn mixed_strips_predictors_and_orientation() {
    let (w, h) = (32, 360);
    let mut f = fixture(Vec::new(), Dictionary::new(), w, h, vec![0; w * h * 3]);
    let mut raw = Vec::new();
    let mut xobjects = Dictionary::new();
    let mut y = 0;
    let mut n = 0;
    while y < h {
        let xobject = n % 9 == 0 && y + 2 <= h;
        let height = if xobject { 2 } else { 1 };
        let negative = n % 3 != 1;
        let mut pixels = Vec::new();
        for row in 0..height {
            let local_y = if negative {
                y + row
            } else {
                y + height - 1 - row
            };
            for x in 0..w {
                let rgb = [
                    (x * 7) as u8,
                    (local_y % 256) as u8,
                    ((local_y * 3 + x) % 256) as u8,
                ];
                pixels.extend_from_slice(&rgb);
                let dest = ((h - 1 - local_y) * w + x) * 3;
                f.expected[dest..dest + 3].copy_from_slice(&rgb);
            }
        }
        let predicted = png_predict(&pixels, w, height, 3, (n % 5) as u8);
        let data = zlib(&predicted);
        let d = if negative {
            -(height as i32)
        } else {
            height as i32
        };
        let origin = if negative { y + height } else { y };
        raw.extend_from_slice(format!("q {w} 0 0 {d} 0 {origin} cm ").as_bytes());
        if xobject {
            let id = f.doc.add_object(Stream::new(dictionary! {
                "Type" => "XObject", "Subtype" => "Image", "Width" => w as i64,"Height" => height as i64,
                "BitsPerComponent" => 8,"ColorSpace" => "DeviceRGB","Filter" => "FlateDecode",
                "DecodeParms" => dictionary! { "Predictor" => 15,"Columns" => w as i64,"Colors" => 3 },
            },data));
            xobjects.set(format!("Strip{n}"), id);
            raw.extend_from_slice(format!("/Strip{n} Do Q\n").as_bytes());
        } else {
            raw.extend_from_slice(format!("BI /CS/RGB /W {w} /H 1 /BPC 8 /F/Fl /DP<</Predictor 15 /Columns {w} /Colors 3>> ID ").as_bytes());
            raw.extend_from_slice(&data);
            raw.extend_from_slice(b" EI Q\n");
        }
        // Neutros dentro de la racha, con W y W* y metadatos que contienen
        // cadenas/hex con falsos operadores.
        if n % 31 == 0 {
            raw.extend_from_slice(
                b"q 0 0 1 1 re W* n Q /Figure <</ActualText (BI EI re f) /X <4549>>> BDC EMC\n",
            );
        }
        y += height;
        n += 1;
    }
    pad(&mut raw);
    let form = f
        .doc
        .get_object_mut(f.form)
        .unwrap()
        .as_stream_mut()
        .unwrap();
    form.dict
        .set("Resources", dictionary! { "XObject" => xobjects });
    form.set_content(zlib(&raw));
    assert_eq!(raster_rebuild::rebuild_banded_rasters(&mut f.doc).images, 1);
    assert_pixels(&f);
    f.doc.prune_objects();
    assert_eq!(
        f.doc
            .objects
            .values()
            .filter(|o| o.as_stream().ok().is_some_and(|s| s
                .dict
                .get(b"Subtype")
                .and_then(Object::as_name)
                .ok()
                == Some(b"Image")))
            .count(),
        1,
        "las tiras sin referencias se podan"
    );
    check_gray_raw_and_flate_strips();
}

fn check_gray_raw_and_flate_strips() {
    let (w, h) = (8, 300);
    let mut raw = Vec::new();
    let mut expected = vec![0; w * h];
    for y in 0..h {
        let pixels = [b' ', b'E', b'I', b' ', 0, 10, 255, (y % 255) as u8];
        let data = if y % 2 == 0 {
            pixels.to_vec()
        } else {
            zlib(&pixels)
        };
        let filter = if y % 2 == 0 { "" } else { "/F/Fl" };
        raw.extend_from_slice(
            format!(
                "q 8 0 0 -1 -4 {} cm BI /W 8 /H 1 /CS/G /BPC 8 {filter} ID\r\n",
                y as i32 - 9
            )
            .as_bytes(),
        );
        raw.extend_from_slice(&data);
        raw.extend_from_slice(b" EI Q\n");
        expected[(h - 1 - y) * w..(h - y) * w].copy_from_slice(&pixels);
    }
    pad(&mut raw);
    let mut f = fixture(raw, Dictionary::new(), w, h, expected);
    assert_eq!(raster_rebuild::rebuild_banded_rasters(&mut f.doc).images, 1);
    assert_pixels(&f);
    assert_eq!(
        raster(&f)
            .1
            .dict
            .get(b"ColorSpace")
            .unwrap()
            .as_name()
            .unwrap(),
        b"DeviceGray"
    );
    let ops = Content::decode(&crate::raw(&f)).unwrap();
    let cm = ops
        .operations
        .iter()
        .find(|op| op.operator == "cm")
        .unwrap();
    assert_eq!(cm.operands[4].as_i64().unwrap(), -4);
    assert_eq!(cm.operands[5].as_i64().unwrap(), -10);
}

#[test]
fn partial_coverage_has_exact_soft_mask() {
    let (w, h) = (32, 32);
    let mut bytes = Vec::new();
    let mut mask = vec![0u8; w * h];
    for y in 0..h {
        for x in 0..w {
            if (x + y) % 3 == 0 {
                continue;
            }
            bytes.extend_from_slice(format!("0.5 g {x} {y} 1 1 re f*\n").as_bytes());
            mask[(h - 1 - y) * w + x] = 255;
        }
    }
    // Superposición: el último rectángulo gana, incluso con alto variable.
    bytes.extend_from_slice(b"1 g 0 0 1 4 re f\n0.25 g /Part BMC EMC\n");
    for y in 0..4 {
        mask[(h - 1 - y) * w] = 255;
    }
    pad(&mut bytes);
    let mut f = fixture(bytes, Dictionary::new(), w, h, Vec::new());
    assert_eq!(raster_rebuild::rebuild_banded_rasters(&mut f.doc).images, 1);
    let (_, image) = raster(&f);
    assert_eq!(
        image.dict.get(b"ColorSpace").unwrap().as_name().unwrap(),
        b"DeviceGray"
    );
    let mask_id = image.dict.get(b"SMask").unwrap().as_reference().unwrap();
    assert_eq!(
        stream(&f.doc, mask_id).decompressed_content().unwrap(),
        mask
    );
    let bitmap = image.decompressed_content().unwrap();
    let ops = Content::decode(&raw(&f)).unwrap();
    let last_color = ops
        .operations
        .iter()
        .rev()
        .find(|op| op.operator == "g")
        .unwrap();
    assert_eq!(
        last_color.operands[0].as_float().unwrap(),
        0.25,
        "estado de color posterior intacto"
    );
    for y in 0..4 {
        assert_eq!(bitmap[(h - 1 - y) * w], 255);
    }
}

fn assert_unchanged(f: &mut Fixture, label: &str) {
    let before = f.doc.objects.clone();
    assert_eq!(
        raster_rebuild::rebuild_banded_rasters(&mut f.doc).images,
        0,
        "{label}"
    );
    assert_eq!(
        f.doc.objects, before,
        "byte a byte, también recursos: {label}"
    );
}
/// Agrega dentro de la racha un rect que pisa píxeles ya pintados.
fn overlap(f: &mut Fixture) {
    let bytes =
        String::from_utf8(raw(f))
            .unwrap()
            .replacen("EMC\n", "0.5 g 0 0 1 4 re f\nEMC\n", 1);
    replace_raw(f, bytes.as_bytes());
}
fn replace_raw(f: &mut Fixture, bytes: &[u8]) {
    f.doc
        .get_object_mut(f.form)
        .unwrap()
        .as_stream_mut()
        .unwrap()
        .set_content(zlib(bytes));
}
#[test]
fn ambiguous_or_unsupported_streams_are_untouched() {
    let f = gradient();
    let original = raw(&f);
    // Un `gs` que no resuelve deja el estado gráfico desconocido.
    let changed =
        String::from_utf8(original.clone())
            .unwrap()
            .replacen("rg ", "rg /Missing gs ", 1);
    assert_ne!(changed.as_bytes(), original, "fixture gs sin resolver");
    let mut f = gradient();
    replace_raw(&mut f, changed.as_bytes());
    assert_unchanged(&mut f, "gs sin resolver");
    let mut short = b"0 g\n".to_vec();
    for x in 0..255 {
        short.extend_from_slice(format!("{x} 0 1 1 re f\n").as_bytes());
    }
    pad(&mut short);
    let mut f = fixture(short, Dictionary::new(), 255, 1, Vec::new());
    assert_unchanged(&mut f, "255 elementos");
    let mut f = gradient();
    f.doc
        .get_object_mut(f.page)
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set(
            "Resources",
            dictionary! {
                "ExtGState" => dictionary! { "Transparent" => dictionary! { "ca" => 0.5 } },
                "XObject" => dictionary! { "Scan" => f.form },
            },
        );
    f.doc
        .get_object_mut(f.content)
        .unwrap()
        .as_stream_mut()
        .unwrap()
        .set_plain_content(b"/Transparent gs /Scan Do".to_vec());
    // Con alfa heredado, una superposición dentro de la racha compondría dos
    // veces el mismo píxel: la imagen única no es equivalente.
    overlap(&mut f);
    assert_unchanged(&mut f, "alpha heredado de página con superposición");
    // Un form compartido con una página opaca sigue bloqueado si otro
    // usuario hereda transparencia: el orden de las páginas no importa.
    let safe_page = f.doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => f.doc.get_dictionary(f.page).unwrap().get(b"Parent").unwrap().clone(),
        "Contents" => f.content,
        "Resources" => dictionary! { "XObject" => dictionary! { "Scan" => f.form } },
    });
    let parent = f
        .doc
        .get_dictionary(f.page)
        .unwrap()
        .get(b"Parent")
        .unwrap()
        .as_reference()
        .unwrap();
    let pages = f.doc.get_object_mut(parent).unwrap().as_dict_mut().unwrap();
    pages.set("Kids", vec![safe_page.into(), f.page.into()]);
    pages.set("Count", 2);
    assert_unchanged(&mut f, "form compartido por página transparente");
    let mut f = gradient();
    f.doc
        .get_object_mut(f.content)
        .unwrap()
        .as_stream_mut()
        .unwrap()
        .set_plain_content(b"/Unknown gs /Scan Do".to_vec());
    assert_unchanged(&mut f, "estado heredado sin resolver");
    let mut bytes = b"q 1 0 0 -1 0 1 cm /Strip Do Q\n".repeat(256);
    pad(&mut bytes);
    let mut f = fixture(bytes, Dictionary::new(), 1, 1, Vec::new());
    let mask = f.doc.add_object(Stream::new(
        dictionary! { "Subtype" => "Image", "Width" => 1,"Height" => 1 },
        vec![255],
    ));
    let image = f.doc.add_object(Stream::new(dictionary! {
        "Type" => "XObject","Subtype" => "Image","Width" => 1,"Height" => 1,"BitsPerComponent" => 8,"ColorSpace" => "DeviceGray","SMask" => mask,
    },vec![128]));
    f.doc
        .get_object_mut(f.form)
        .unwrap()
        .as_stream_mut()
        .unwrap()
        .dict
        .set(
            "Resources",
            dictionary! { "XObject" => dictionary! { "Strip" => image } },
        );
    assert_unchanged(&mut f, "tira con SMask");
    let strip = f
        .doc
        .get_object_mut(image)
        .unwrap()
        .as_stream_mut()
        .unwrap();
    strip.dict.remove(b"SMask");
    strip.dict.set("Filter", "FlateDecode");
    let mut truncated = zlib(&[128]);
    truncated.pop();
    strip.set_content(truncated);
    assert_unchanged(&mut f, "zlib sin checksum completo");

    let mut f = gradient();
    let before = f.doc.objects.clone();
    assert_eq!(
        raster_rebuild::rebuild_with_limits(&mut f.doc, Some(100), None).images,
        0
    );
    assert_eq!(f.doc.objects, before, "límite de imagen");
    assert_eq!(
        raster_rebuild::rebuild_with_limits(&mut f.doc, None, Some(100)).images,
        0
    );
    assert_eq!(f.doc.objects, before, "límite de inflación");
    let mut huge = b"0 g 0 0 100000000 100000000 re f\n".repeat(256);
    pad(&mut huge);
    let mut f = fixture(huge, Dictionary::new(), 1, 1, Vec::new());
    assert_unchanged(&mut f, "límite de 64 Mpx");
    for tail in [
        b"(sin cerrar".as_slice(),
        b"<12gg>",
        b"<</X (sin cerrar)",
        b"BI /W 1 ID ",
        b"1 2",
    ] {
        let mut f = gradient();
        let mut bytes = raw(&f);
        bytes.extend_from_slice(tail);
        replace_raw(&mut f, &bytes);
        assert_unchanged(&mut f, "parseo truncado");
    }
}

#[test]
fn ebook_pipeline_produces_smaller_jpeg() {
    let mut f = gradient();
    let mut input = Vec::new();
    f.doc.save_to(&mut input).unwrap();
    let result = compress(
        &input,
        &CompressOptions {
            profile: Profile::Ebook,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(
        result.output.len() < input.len(),
        "{} < {}",
        result.output.len(),
        input.len()
    );
    let doc = Document::load_mem(&result.output).unwrap();
    let images: Vec<_> = doc
        .objects
        .values()
        .filter_map(|o| o.as_stream().ok())
        .filter(|s| s.dict.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Image"))
        .collect();
    assert_eq!(images.len(), 1);
    assert_eq!(
        images[0].dict.get(b"Filter").unwrap().as_name().unwrap(),
        b"DCTDecode"
    );
    assert!(
        images[0].dict.get(b"Height").unwrap().as_i64().unwrap() < f.height as i64,
        "DPI del form llega al pipeline"
    );
}

/// Píxeles de la imagen reconstruida iguales al patrón donde la máscara pinta,
/// y huecos exactamente en `holes` (x, y en coordenadas del form).
fn assert_pixels_except(f: &Fixture, holes: &[(usize, usize)]) {
    let (_, image) = raster(f);
    let bitmap = image.decompressed_content().unwrap();
    let mut mask = vec![255u8; f.width * f.height];
    for &(x, y) in holes {
        mask[(f.height - 1 - y) * f.width + x] = 0;
    }
    match image.dict.get(b"SMask") {
        Ok(m) => {
            let id = m.as_reference().unwrap();
            assert_eq!(stream(&f.doc, id).decompressed_content().unwrap(), mask);
        }
        Err(_) => assert!(holes.is_empty(), "faltan huecos en la máscara"),
    }
    for (i, &m) in mask.iter().enumerate() {
        if m == 255 {
            assert_eq!(
                bitmap[i * 3..i * 3 + 3],
                f.expected[i * 3..i * 3 + 3],
                "píxel {i}"
            );
        }
    }
}

#[test]
fn foreign_operators_split_the_run_and_keep_their_place() {
    // Lo que no es pintura de grilla corta la racha y queda en su lugar; el
    // resto se reconstruye igual. El primer rect del degradado es (0,0) 1×1.
    for (from, to, foreign, holes) in [
        ("0 0 1 1 re", "0.25 0 1 1 re", "0.25 0 1 1 re", vec![(0, 0)]),
        ("rg ", "k ", " k ", vec![(0, 0)]),
        (
            "rg ",
            "rg BT /F 12 Tf (texto) Tj ET ",
            "BT /F 12 Tf (texto) Tj ET",
            vec![],
        ),
        ("rg ", "rg q 0 0 m 5 0 l 5 5 l h W* n Q ", "", vec![]),
        (
            "rg ",
            "rg q 0 0 5 5 re W* n 0 0 1 rg Q ",
            "0 0 5 5 re W* n",
            vec![],
        ),
    ] {
        let mut f = gradient();
        let changed = String::from_utf8(raw(&f)).unwrap().replacen(from, to, 1);
        replace_raw(&mut f, changed.as_bytes());
        assert_eq!(
            raster_rebuild::rebuild_banded_rasters(&mut f.doc).images,
            1,
            "{to}"
        );
        let after = String::from_utf8_lossy(&raw(&f)).into_owned();
        let at = after.find("Do").unwrap();
        if !foreign.is_empty() {
            let pos = after
                .find(foreign)
                .unwrap_or_else(|| panic!("{foreign} se perdió"));
            assert!(pos < at, "{foreign} debe quedar antes de la imagen");
        }
        assert_pixels_except(&f, &holes);
    }
}

#[test]
fn transparency_group_and_inherited_alpha_without_overlap_rebuild() {
    // PDF24/Ghostscript marca cada form con /Group de transparencia; con
    // pintura opaca no cambia el render.
    let mut f = gradient();
    let group = f
        .doc
        .add_object(dictionary! { "Type" => "Group", "S" => "Transparency", "I" => true });
    f.doc
        .get_object_mut(f.form)
        .unwrap()
        .as_stream_mut()
        .unwrap()
        .dict
        .set("Group", group);
    assert_eq!(raster_rebuild::rebuild_banded_rasters(&mut f.doc).images, 1);
    assert_pixels(&f);

    // Alfa heredado sin superposición: cada píxel se compone una sola vez con
    // el mismo estado, igual que la imagen que lo reemplaza.
    let mut f = gradient();
    f.doc
        .get_object_mut(f.page)
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set(
            "Resources",
            dictionary! {
                "ExtGState" => dictionary! { "Transparent" => dictionary! { "ca" => 0.5 } },
                "XObject" => dictionary! { "Scan" => f.form },
            },
        );
    f.doc
        .get_object_mut(f.content)
        .unwrap()
        .as_stream_mut()
        .unwrap()
        .set_plain_content(b"/Transparent gs /Scan Do".to_vec());
    assert_eq!(raster_rebuild::rebuild_banded_rasters(&mut f.doc).images, 1);
    assert_pixels(&f);
}

#[test]
fn strips_listed_also_in_page_resources_are_removed_from_both() {
    // doc-RASTER: Ghostscript lista las tiras en el form (que las usa) y otra
    // vez en la página (que sólo pinta el form). Tras reconstruir, ninguno
    // de los dos diccionarios debe seguir apuntándolas.
    let (w, h) = (8usize, 300usize);
    let mut bytes = Vec::new();
    let mut names = Dictionary::new();
    let mut doc_images = Vec::new();
    let mut f = fixture(Vec::new(), Dictionary::new(), w, h, Vec::new());
    for y in 0..h {
        let row: Vec<u8> = (0..w).map(|x| ((x * 31 + y * 7) % 256) as u8).collect();
        let id = f.doc.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Image", "Width" => w as i64, "Height" => 1,
                "BitsPerComponent" => 8, "ColorSpace" => "DeviceGray",
            },
            row,
        ));
        let name = format!("S{y}");
        names.set(name.clone(), id);
        doc_images.push(id);
        bytes.extend_from_slice(format!("q {w} 0 0 -1 0 {} cm /{name} Do Q\n", y + 1).as_bytes());
    }
    pad(&mut bytes);
    replace_raw(&mut f, &bytes);
    f.doc
        .get_object_mut(f.form)
        .unwrap()
        .as_stream_mut()
        .unwrap()
        .dict
        .set("Resources", dictionary! { "XObject" => names.clone() });
    let mut page_x = names;
    page_x.set("Scan", f.form);
    f.doc
        .get_object_mut(f.page)
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set("Resources", dictionary! { "XObject" => page_x });
    assert_eq!(raster_rebuild::rebuild_banded_rasters(&mut f.doc).images, 1);
    let form_x = stream(&f.doc, f.form)
        .dict
        .get(b"Resources")
        .unwrap()
        .as_dict()
        .unwrap()
        .get(b"XObject")
        .unwrap()
        .as_dict()
        .unwrap()
        .clone();
    let page = f.doc.get_dictionary(f.page).unwrap();
    let page_x = page
        .get(b"Resources")
        .unwrap()
        .as_dict()
        .unwrap()
        .get(b"XObject")
        .unwrap()
        .as_dict()
        .unwrap();
    for id in doc_images {
        let r = Object::Reference(id);
        assert!(form_x.iter().all(|(_, v)| *v != r), "tira en el form");
        assert!(page_x.iter().all(|(_, v)| *v != r), "tira en la página");
    }
    assert!(page_x.has(b"Scan"), "el form sigue en la página");
}

#[test]
fn rebuilt_scan_with_few_colors_still_goes_to_jpeg() {
    // Los rects-píxel cuantizan el grano del escaneo: el clasificador lo ve
    // como línea (pocos colores). Por procedencia es un escaneo → JPEG.
    let (w, h) = (300usize, 400usize);
    let mut bytes = Vec::new();
    let mut seed = 7u32;
    for x in 0..w {
        let mut y = 0;
        while y < h {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let rh = 1 + (seed >> 16) as usize % 3;
            let rh = rh.min(h - y);
            let v = [0.8, 0.82, 0.84, 0.2][(seed >> 8) as usize % 4];
            bytes.extend_from_slice(format!("{v} g {x} {y} 1 {rh} re f\n").as_bytes());
            y += rh;
        }
    }
    pad(&mut bytes);
    let mut f = fixture(bytes, Dictionary::new(), w, h, Vec::new());
    let mut input = Vec::new();
    f.doc.save_to(&mut input).unwrap();
    let result = compress(
        &input,
        &CompressOptions {
            profile: Profile::Ebook,
            ..Default::default()
        },
    )
    .unwrap();
    let doc = Document::load_mem(&result.output).unwrap();
    let filters: Vec<_> = doc
        .objects
        .values()
        .filter_map(|o| o.as_stream().ok())
        .filter(|s| s.dict.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Image"))
        .map(|s| s.dict.get(b"Filter").unwrap().as_name().unwrap().to_vec())
        .collect();
    assert_eq!(filters, vec![b"DCTDecode".to_vec()]);
}

#[test]
fn uses_inside_forms_lower_the_dpi_or_leave_it_unknown() {
    let mut f = gradient();
    let image = f.doc.add_object(Stream::new(
        dictionary! { "Subtype" => "Image", "Width" => 100, "Height" => 100 },
        vec![],
    ));
    let form = f
        .doc
        .get_object_mut(f.form)
        .unwrap()
        .as_stream_mut()
        .unwrap();
    form.dict.set(
        "Resources",
        dictionary! { "XObject" => dictionary! { "Im" => image } },
    );
    form.set_content(zlib(b"q 200 0 0 200 0 0 cm /Im Do Q"));
    // La página escala el form a 1/4: 50 pt → 144 dpi.
    let mut dpi = std::collections::HashMap::from([(image, 720.0)]);
    raster_rebuild::include_form_uses(&f.doc, &mut dpi, None);
    assert_eq!(dpi.get(&image), Some(&144.0));
    // Contenido ilegible: no se sabe el uso grande, así que no se reduce.
    replace_raw(&mut f, b"(sin cerrar");
    let mut dpi = std::collections::HashMap::from([(image, 720.0)]);
    raster_rebuild::include_form_uses(&f.doc, &mut dpi, None);
    assert!(dpi.is_empty());
}
