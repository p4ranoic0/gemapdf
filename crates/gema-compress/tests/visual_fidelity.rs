//! Comprimir no debe cambiar lo que se ve: cada caso pinta la página original
//! y la comprimida con el mismo intérprete mínimo y compara los píxeles.
//! Fixtures sintéticos; el intérprete sólo cubre lo que estos usan.
use gema_compress::{compress, CompressOptions, CompressResult, Profile};
use lopdf::{content::Content, dictionary, Dictionary, Document, Object, Stream};
use std::io::Write;

const PAGE: i64 = 600;

fn flate(raw: &[u8]) -> Vec<u8> {
    let mut enc = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::new(1));
    enc.write_all(raw).unwrap();
    enc.finish().unwrap()
}

fn jpeg(raw: &[u8], w: u16, h: u16, color: jpeg_encoder::ColorType) -> Vec<u8> {
    let mut out = Vec::new();
    jpeg_encoder::Encoder::new(&mut out, 98)
        .encode(raw, w, h, color)
        .unwrap();
    out
}

fn image(filter: &str, cs: Object, side: i64, bytes: Vec<u8>) -> Stream {
    Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Image", "Width" => side, "Height" => side,
            "BitsPerComponent" => 8, "ColorSpace" => cs, "Filter" => filter,
        },
        bytes,
    )
}

fn page(mut doc: Document, resources: Dictionary, content: &[u8]) -> Vec<u8> {
    let pages = doc.new_object_id();
    let content = doc.add_object(Stream::new(
        dictionary! { "Filter" => "FlateDecode" },
        flate(content),
    ));
    let page = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages, "Contents" => content, "Resources" => resources,
        "MediaBox" => vec![0.into(), 0.into(), PAGE.into(), PAGE.into()],
    });
    doc.objects.insert(
        pages,
        dictionary! { "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1 }.into(),
    );
    let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    doc.trailer.set("Root", root);
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

/// Página con fondo verde y la imagen encima, a página completa.
fn single(stream: Stream) -> Vec<u8> {
    let mut doc = Document::with_version("1.5");
    let id = doc.add_object(stream);
    page(
        doc,
        dictionary! { "XObject" => dictionary! { "Im" => id } },
        b"0 1 0 rg 0 0 600 600 re f q 600 0 0 600 0 0 cm /Im Do Q",
    )
}

fn squeeze(input: &[u8]) -> CompressResult {
    compress(
        input,
        &CompressOptions {
            profile: Profile::Screen,
            ..Default::default()
        },
    )
    .unwrap()
}

// --- intérprete mínimo -----------------------------------------------------

fn deref<'a>(doc: &'a Document, o: &'a Object) -> &'a Object {
    doc.dereference(o).unwrap().1
}

fn sub<'a>(doc: &'a Document, d: &'a Dictionary, key: &[u8]) -> Option<&'a Dictionary> {
    d.get(key).ok().map(|o| deref(doc, o).as_dict().unwrap())
}

fn floats(doc: &Document, d: &Dictionary, key: &[u8]) -> Option<Vec<f32>> {
    let array = deref(doc, d.get(key).ok()?).as_array().ok()?;
    Some(array.iter().map(|v| v.as_float().unwrap()).collect())
}

struct Picture {
    w: usize,
    h: usize,
    /// RGB y si el píxel se pinta.
    px: Vec<([f32; 3], bool)>,
}

fn cmyk(v: &[f32]) -> [f32; 3] {
    [0, 1, 2].map(|i| (1.0 - v[i]) * (1.0 - v[3]))
}

/// Muestras según ISO 32000-1, 8.9.5: bytes → Decode → espacio de color.
fn picture(doc: &Document, s: &Stream) -> Picture {
    let d = &s.dict;
    let dim = |k: &[u8]| d.get(k).unwrap().as_i64().unwrap() as usize;
    let (w, h) = (dim(b"Width"), dim(b"Height"));
    let raw = if d.get(b"Filter").unwrap().as_name().unwrap() == b"DCTDecode" {
        let mut dec = jpeg_decoder::Decoder::new(s.content.as_slice());
        let px = dec.decode().unwrap();
        if dec.info().unwrap().pixel_format == jpeg_decoder::PixelFormat::CMYK32 {
            // `jpeg-decoder` entrega el CMYK invertido respecto del archivo.
            px.iter().map(|v| 255 - v).collect()
        } else {
            px
        }
    } else {
        s.decompressed_content().unwrap()
    };
    let n = raw.len() / (w * h);
    assert_eq!(raw.len(), n * w * h);
    let cs = deref(doc, d.get(b"ColorSpace").unwrap());
    let family = match cs {
        Object::Array(a) => a[0].as_name().unwrap(),
        other => other.as_name().unwrap(),
    };
    let indexed = family == b"Indexed";
    let decode = floats(doc, d, b"Decode");
    let mask = floats(doc, d, b"Mask");
    let px = raw
        .chunks_exact(n)
        .map(|p| {
            let hidden = mask.as_ref().is_some_and(|m| {
                p.iter()
                    .enumerate()
                    .all(|(i, v)| (m[2 * i]..=m[2 * i + 1]).contains(&f32::from(*v)))
            });
            let top = if indexed { 255.0 } else { 1.0 };
            let v: Vec<f32> = p
                .iter()
                .enumerate()
                .map(|(i, v)| {
                    let (lo, hi) = decode
                        .as_ref()
                        .map_or((0.0, top), |x| (x[2 * i], x[2 * i + 1]));
                    lo + f32::from(*v) / 255.0 * (hi - lo)
                })
                .collect();
            let rgb = match family {
                b"DeviceGray" => [v[0]; 3],
                b"DeviceRGB" => [v[0], v[1], v[2]],
                b"DeviceCMYK" => cmyk(&v),
                // Los fixtures usan tinta negra: 1 = tinta plena.
                b"Separation" => [1.0 - v[0]; 3],
                b"Indexed" => {
                    let table = cs.as_array().unwrap()[3].as_str().unwrap();
                    let at = v[0].round() as usize * 3;
                    [0, 1, 2].map(|i| f32::from(table[at + i]) / 255.0)
                }
                other => panic!("espacio fuera del intérprete: {other:?}"),
            };
            (rgb, !hidden)
        })
        .collect();
    Picture { w, h, px }
}

type Matrix = [f32; 4]; // escala x, escala y, dx, dy

struct Canvas {
    side: usize,
    scale: f32,
    px: Vec<[f32; 3]>,
}

impl Canvas {
    /// Recorre los píxeles de `[x0, y0, x1, y1]` con su posición relativa.
    fn cover(&mut self, r: [f32; 4], paint: impl Fn(f32, f32) -> Option<[f32; 3]>) {
        let s = self.scale;
        for y in 0..self.side {
            let py = (self.side - 1 - y) as f32 + 0.5;
            if py < r[1] * s || py >= r[3] * s {
                continue;
            }
            for x in 0..self.side {
                let cx = x as f32 + 0.5;
                if cx < r[0] * s || cx >= r[2] * s {
                    continue;
                }
                let (u, v) = (
                    (cx / s - r[0]) / (r[2] - r[0]),
                    (py / s - r[1]) / (r[3] - r[1]),
                );
                if let Some(c) = paint(u, v) {
                    self.px[y * self.side + x] = c;
                }
            }
        }
    }

    fn run(&mut self, doc: &Document, resources: &Dictionary, content: &[u8], start: Matrix) {
        let mut state = (start, [0.0f32; 3]);
        let mut stack = Vec::new();
        let mut path = Vec::new();
        for op in Content::decode(content).unwrap().operations {
            let n: Vec<f32> = op
                .operands
                .iter()
                .filter_map(|o| o.as_float().ok())
                .collect();
            let m = state.0;
            match op.operator.as_str() {
                "q" => stack.push(state),
                "Q" => state = stack.pop().unwrap(),
                "cm" => {
                    state.0 = [
                        n[0] * m[0],
                        n[3] * m[1],
                        n[4] * m[0] + m[2],
                        n[5] * m[1] + m[3],
                    ]
                }
                "g" => state.1 = [n[0]; 3],
                "rg" => state.1 = [n[0], n[1], n[2]],
                "re" => path.push([
                    n[0] * m[0] + m[2],
                    n[1] * m[1] + m[3],
                    (n[0] + n[2]) * m[0] + m[2],
                    (n[1] + n[3]) * m[1] + m[3],
                ]),
                "f" => {
                    for r in path.drain(..) {
                        self.cover(r, |_, _| Some(state.1));
                    }
                }
                "Do" => {
                    let names = sub(doc, resources, b"XObject").unwrap();
                    let s = deref(doc, names.get(op.operands[0].as_name().unwrap()).unwrap())
                        .as_stream()
                        .unwrap();
                    if s.dict.get(b"Subtype").unwrap().as_name().unwrap() == b"Form" {
                        let own = sub(doc, &s.dict, b"Resources").unwrap();
                        self.run(doc, own, &s.get_plain_content().unwrap(), m);
                        continue;
                    }
                    let p = picture(doc, s);
                    let soft = s
                        .dict
                        .get(b"SMask")
                        .ok()
                        .map(|o| picture(doc, deref(doc, o).as_stream().unwrap()));
                    let at = |p: &Picture, u: f32, v: f32| {
                        let x = ((u * p.w as f32) as usize).min(p.w - 1);
                        let y = (((1.0 - v) * p.h as f32) as usize).min(p.h - 1);
                        p.px[y * p.w + x]
                    };
                    let r = [m[2], m[3], m[0] + m[2], m[1] + m[3]];
                    self.cover(r, |u, v| {
                        let (rgb, shown) = at(&p, u, v);
                        let shown = shown && soft.as_ref().is_none_or(|s| at(s, u, v).0[0] > 0.5);
                        shown.then_some(rgb)
                    });
                }
                other => panic!("operador fuera del intérprete: {other}"),
            }
        }
    }
}

fn render(pdf: &[u8], scale: f32) -> Vec<[f32; 3]> {
    let doc = Document::load_mem(pdf).unwrap();
    let id = doc.get_pages()[&1];
    let side = (PAGE as f32 * scale) as usize;
    let mut canvas = Canvas {
        side,
        scale,
        px: vec![[1.0; 3]; side * side],
    };
    let resources = sub(&doc, doc.get_dictionary(id).unwrap(), b"Resources").unwrap();
    let content = doc.get_page_content(id).unwrap();
    canvas.run(&doc, resources, &content, [1.0, 1.0, 0.0, 0.0]);
    canvas.px
}

/// Diferencia media por canal, en niveles de 0 a 255.
fn difference(before: &[u8], after: &[u8], scale: f32) -> f32 {
    let (a, b) = (render(before, scale), render(after, scale));
    let sum: f32 = a
        .iter()
        .zip(&b)
        .flat_map(|(a, b)| (0..3).map(move |i| (a[i] - b[i]).abs()))
        .sum();
    sum / (a.len() * 3) as f32 * 255.0
}

#[track_caller]
fn assert_same_look(input: &[u8], result: &CompressResult, scale: f32) {
    let d = difference(input, &result.output, scale);
    assert!(d < 6.0, "la página cambió: diferencia media {d}");
}

/// Tono continuo suave: `channels` canales, valores en 30..=225.
fn smooth(side: usize, channels: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(side * side * channels);
    for y in 0..side {
        for x in 0..side {
            for c in 0..channels {
                let (fx, fy) = (x as f32 / side as f32, y as f32 / side as f32);
                let v = ((fx * (3.0 + c as f32) + fy * 5.0 + c as f32).sin() + 1.0) * 97.0;
                out.push((v + 30.0) as u8 + ((x * 7 + y * 13) % 4) as u8);
            }
        }
    }
    out
}

fn black_ink() -> Object {
    vec![
        "Separation".into(),
        "Black".into(),
        "DeviceCMYK".into(),
        dictionary! {
            "FunctionType" => 2, "Domain" => vec![0.into(), 1.into()], "N" => 1,
            "C0" => vec![0.into(), 0.into(), 0.into(), 0.into()],
            "C1" => vec![0.into(), 0.into(), 0.into(), 1.into()],
        }
        .into(),
    ]
    .into()
}

fn indexed_rgb(table: Vec<u8>) -> Object {
    let top = (table.len() / 3 - 1) as i64;
    vec![
        "Indexed".into(),
        "DeviceRGB".into(),
        top.into(),
        Object::String(table, lopdf::StringFormat::Hexadecimal),
    ]
    .into()
}

// --- casos -----------------------------------------------------------------

#[test]
fn inverted_cmyk_jpeg_keeps_its_colors() {
    let bytes = jpeg(&smooth(600, 4), 600, 600, jpeg_encoder::ColorType::Cmyk);
    let mut s = image("DCTDecode", "DeviceCMYK".into(), 600, bytes);
    let input = single(s.clone());
    assert_same_look(&input, &squeeze(&input), 0.5);
    s.dict.set(
        "Decode",
        [1, 0]
            .repeat(4)
            .into_iter()
            .map(Object::from)
            .collect::<Vec<_>>(),
    );
    let input = single(s);
    assert_same_look(&input, &squeeze(&input), 0.5);
}

#[test]
fn indexed_with_decode_keeps_its_colors() {
    let table: Vec<u8> = (0..=255u8).flat_map(|i| [i, 255 - i, i / 2]).collect();
    for decode in [[0, 255], [255, 0]] {
        let mut s = image(
            "FlateDecode",
            indexed_rgb(table.clone()),
            600,
            flate(&smooth(600, 1)),
        );
        s.dict
            .set("Decode", vec![decode[0].into(), decode[1].into()]);
        let input = single(s);
        assert_same_look(&input, &squeeze(&input), 0.5);
    }
}

#[test]
fn inverted_gray_and_rgb_are_still_compressed() {
    // Aquí `/Decode` sigue valiendo: mismas muestras, mismos componentes.
    for (cs, n, color) in [
        ("DeviceGray", 1, jpeg_encoder::ColorType::Luma),
        ("DeviceRGB", 3, jpeg_encoder::ColorType::Rgb),
    ] {
        let mut s = image(
            "DCTDecode",
            cs.into(),
            600,
            jpeg(&smooth(600, n), 600, 600, color),
        );
        s.dict.set(
            "Decode",
            [1, 0]
                .repeat(n)
                .into_iter()
                .map(Object::from)
                .collect::<Vec<_>>(),
        );
        let input = single(s);
        let result = squeeze(&input);
        assert!(result.output.len() < input.len() / 2, "{cs} se conservó");
        assert_same_look(&input, &result, 0.5);
    }
}

#[test]
fn spot_color_jpeg_keeps_its_colors() {
    let bytes = jpeg(&smooth(600, 1), 600, 600, jpeg_encoder::ColorType::Luma);
    let input = single(image("DCTDecode", black_ink(), 600, bytes));
    assert_same_look(&input, &squeeze(&input), 0.5);
}

#[test]
fn color_key_background_stays_transparent() {
    // Índice 0 = fondo blanco oculto; debe verse el verde de la página.
    let mut table = vec![255, 255, 255];
    table.extend((1..=255u8).flat_map(|i| [i, 255 - i, 200]));
    let mut px = smooth(600, 1);
    for (i, v) in px.iter_mut().enumerate() {
        if i % 600 < 300 {
            *v = 0;
        }
    }
    let mut s = image("FlateDecode", indexed_rgb(table), 600, flate(&px));
    s.dict.set("Mask", vec![0.into(), 0.into()]);
    let input = single(s);
    assert_same_look(&input, &squeeze(&input), 0.5);

    // RGB con pérdida: el fondo deja de coincidir exactamente con la clave.
    let mut px = smooth(600, 3);
    for (i, p) in px.chunks_exact_mut(3).enumerate() {
        if (i % 600 / 3 + i / 600 / 3) % 2 == 0 {
            p.copy_from_slice(&[255, 0, 255]);
        }
    }
    let mut s = image("FlateDecode", "DeviceRGB".into(), 600, flate(&px));
    let key = [255, 255, 0, 0, 255, 255];
    s.dict.set("Mask", key.map(Object::from).to_vec());
    let input = single(s);
    assert_same_look(&input, &squeeze(&input), 0.5);
}

fn detailed_jpeg(side: usize) -> Stream {
    // Cuadros de 24 px (10 pt en el uso grande): se pierden si la imagen baja a la dpi del uso chico.
    let mut px = Vec::with_capacity(side * side * 3);
    for y in 0..side {
        for x in 0..side {
            let v = if (x / 24 + y / 24) % 2 == 0 { 40 } else { 215 };
            px.extend_from_slice(&[v, v, (x * 255 / side) as u8]);
        }
    }
    let bytes = jpeg(&px, side as u16, side as u16, jpeg_encoder::ColorType::Rgb);
    image("DCTDecode", "DeviceRGB".into(), side as i64, bytes)
}

/// El uso grande debe verse como si fuera el único: el perfil lo reduce a su
/// dpi, no a la del uso chico.
fn assert_as_sharp_as_large_use_alone(input: &[u8]) {
    let mut doc = Document::with_version("1.5");
    let id = doc.add_object(detailed_jpeg(1200));
    let alone = page(
        doc,
        dictionary! { "XObject" => dictionary! { "Im" => id } },
        b"q 500 0 0 500 0 0 cm /Im Do Q",
    );
    let expected = difference(&alone, &squeeze(&alone).output, 1.0);
    let actual = difference(input, &squeeze(input).output, 1.0);
    assert!(
        actual < expected + 0.5,
        "uso grande borroso: {actual} contra {expected}"
    );
}

#[test]
fn image_used_twice_stays_sharp_in_the_large_use() {
    let mut doc = Document::with_version("1.5");
    let id = doc.add_object(detailed_jpeg(1200));
    let input = page(
        doc,
        dictionary! { "XObject" => dictionary! { "Im" => id } },
        b"q 500 0 0 500 0 0 cm /Im Do Q q 36 0 0 36 550 550 cm /Im Do Q",
    );
    assert_as_sharp_as_large_use_alone(&input);
}

#[test]
fn image_used_large_inside_a_form_stays_sharp() {
    let mut doc = Document::with_version("1.5");
    let id = doc.add_object(detailed_jpeg(1200));
    let form = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 600.into(), 600.into()],
            "Resources" => dictionary! { "XObject" => dictionary! { "Im" => id } },
        },
        b"q 500 0 0 500 0 0 cm /Im Do Q".to_vec(),
    ));
    let input = page(
        doc,
        dictionary! { "XObject" => dictionary! { "Im" => id, "Fm" => form } },
        b"/Fm Do q 36 0 0 36 550 550 cm /Im Do Q",
    );
    assert_as_sharp_as_large_use_alone(&input);
}

fn image_count(pdf: &[u8]) -> usize {
    Document::load_mem(pdf)
        .unwrap()
        .objects
        .values()
        .filter_map(|o| o.as_stream().ok())
        .filter(|s| s.dict.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Image"))
        .count()
}

/// Página de cuadros `cell`×`cell` unidades, con `unit` puntos por unidad.
fn cells(
    n: usize,
    cell: usize,
    unit: f32,
    color: impl Fn(usize, usize) -> Option<String>,
) -> Vec<u8> {
    let mut content = format!("q {unit} 0 0 {unit} 0 0 cm\n");
    for y in 0..n {
        for x in 0..n {
            if let Some(c) = color(x, y) {
                let (px, py) = (x * cell, y * cell);
                content.push_str(&format!("{c} {px} {py} {cell} {cell} re f\n"));
            }
        }
    }
    content.push_str("Q\n");
    assert!(content.len() > 256 * 1024, "bajo el umbral del detector");
    page(
        Document::with_version("1.5"),
        Dictionary::new(),
        content.as_bytes(),
    )
}

fn dark(x: usize, y: usize) -> bool {
    (x * 7 + y * 13 + x * y) % 5 < 2
}

#[test]
fn vector_qr_codes_and_heat_maps_stay_vector() {
    // Módulos de 6/600 de pulgada (0,25 mm), sólo tinta y con fondo pintado.
    let ink = cells(250, 6, 0.12, |x, y| dark(x, y).then(|| "0.000 g".into()));
    let both = cells(250, 6, 0.12, |x, y| {
        Some(if dark(x, y) { "0 g" } else { "1 g" }.into())
    });
    let heat = cells(150, 10, 0.12, |x, y| {
        let (r, g) = (x as f32 / 150.0, (x * y % 97) as f32 / 97.0);
        Some(format!("{r:.3} {g:.3} 0.4 rg"))
    });
    for (name, input) in [("tinta", ink), ("fondo", both), ("calor", heat)] {
        let result = squeeze(&input);
        assert_eq!(image_count(&result.output), 0, "{name} se rasterizó");
        assert!(
            difference(&input, &result.output, 3.0) < 0.01,
            "{name} cambió"
        );
    }
}

#[test]
fn unit_cells_at_low_resolution_are_never_lossy() {
    // Celdas de 1 unidad = 2 pt: 36 dpi, imposible como píxel de un escaneo.
    let heat = cells(300, 1, 2.0, |x, y| {
        let (r, g) = (x as f32 / 300.0, (x * y % 97) as f32 / 97.0);
        Some(format!("{r:.3} {g:.3} 0.4 rg"))
    });
    let result = squeeze(&heat);
    assert_eq!(
        image_count(&result.output),
        1,
        "el detector sí la reconstruye"
    );
    let d = difference(&heat, &result.output, 1.0);
    assert!(d < 0.5, "mapa de calor alterado: {d}");
}
