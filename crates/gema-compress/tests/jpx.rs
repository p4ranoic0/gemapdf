//! `/JPXDecode` (JPEG 2000) en el pipeline de imágenes: las del perfil que
//! decodifica `gema-jpx` se recodifican a JPEG como cualquier escaneo; las demás
//! se conservan intactas con el motivo `jpx`.
use gema_compress::{compress, CompressOptions, ImageAction, ImageSkipReason, Profile};
use lopdf::{dictionary, Document, Object, Stream};

const GRAD: &[u8] = include_bytes!("fixtures/jpx-rgb-400x320.jp2");
const GRAY: &[u8] = include_bytes!("fixtures/jpx-gray-400x320.jp2");
const REV53: &[u8] = include_bytes!("fixtures/jpx-rev53-400x320.jp2");
// Codestream crudo sintético, generado con OpenJPEG 2.5.4 por fixtures/make-jpx.sh:
// RAW planar 400×320×4, 8 bits, -I -n 6 -b 32,32 -p RLCP
// -r 80,60,50,40,30,20 -mct 1 -t 128,128 -TP R. MCT sólo en C,M,Y; K no es alfa.
// Parches CMYK [255,0,0,0] y [50,100,150,40] sobre grano fijo.
const CMYK: &[u8] = include_bytes!("fixtures/jpx-cmyk-400x320.j2k");

/// Una página con una sola imagen JPX dibujada a `dpi` efectivos. Como en los
/// escaneos reales, el diccionario no trae `/ColorSpace` ni `/BitsPerComponent`
/// salvo que `extra` los agregue.
fn jpx_pdf(jp2: &[u8], w: u32, h: u32, dpi: f32, extra: lopdf::Dictionary) -> Vec<u8> {
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let mut dict = dictionary! {
        "Type" => "XObject", "Subtype" => "Image",
        "Width" => w as i64, "Height" => h as i64, "Filter" => "JPXDecode",
    };
    for (k, v) in extra.into_iter() {
        dict.set(k, v);
    }
    let img_id = doc.add_object(Stream::new(dict, jp2.to_vec()));
    let (pw, ph) = (w as f32 * 72.0 / dpi, h as f32 * 72.0 / dpi);
    let content_id = doc.add_object(Stream::new(
        dictionary! {},
        format!("q {pw} 0 0 {ph} 0 0 cm /Im0 Do Q").into_bytes(),
    ));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages_id, "Contents" => content_id,
        "Resources" => dictionary! { "XObject" => dictionary! { "Im0" => img_id } },
        "MediaBox" => vec![0.into(), 0.into(), pw.into(), ph.into()],
    });
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1,
        }),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).unwrap();
    bytes
}

fn screen() -> CompressOptions {
    CompressOptions {
        profile: Profile::Screen,
        ..Default::default()
    }
}

/// El único XObject de imagen de la salida: (diccionario, bytes).
fn only_image(pdf: &[u8]) -> (lopdf::Dictionary, Vec<u8>) {
    let doc = Document::load_mem(pdf).unwrap();
    let mut found = doc.objects.values().filter_map(|o| {
        let s = o.as_stream().ok()?;
        (s.dict.get(b"Subtype").ok()?.as_name().ok()? == b"Image")
            .then(|| (s.dict.clone(), s.content.clone()))
    });
    let one = found.next().expect("una imagen");
    assert!(found.next().is_none());
    one
}

fn name(d: &lopdf::Dictionary, key: &[u8]) -> Vec<u8> {
    d.get(key).unwrap().as_name().unwrap().to_vec()
}

fn int(d: &lopdf::Dictionary, key: &[u8]) -> i64 {
    d.get(key).unwrap().as_i64().unwrap()
}

#[test]
fn jpx_in_profile_becomes_downsampled_jpeg() {
    // 600 dpi efectivos → 72 dpi: 400·0,12 = 48; 320·0,12 = 38,4 → 38.
    let input = jpx_pdf(GRAD, 400, 320, 600.0, dictionary! {});
    let res = compress(&input, &screen()).unwrap();
    let stat = &res.report.images[0];
    assert_eq!(stat.action, ImageAction::Downsampled, "{stat:?}");
    assert_eq!(stat.skip_reason, None);

    let (dict, bytes) = only_image(&res.output);
    assert_eq!(name(&dict, b"Filter"), b"DCTDecode");
    assert_eq!(name(&dict, b"ColorSpace"), b"DeviceRGB");
    assert_eq!((int(&dict, b"Width"), int(&dict, b"Height")), (48, 38));
    assert_eq!(int(&dict, b"BitsPerComponent"), 8);
    assert!(dict.get(b"SMaskInData").is_err());

    // Los píxeles siguen siendo el degradado: contra la decodificación completa
    // remuestreada al mismo tamaño, error medio pequeño.
    let out = image::load_from_memory(&bytes).unwrap().to_rgb8();
    assert_eq!(out.dimensions(), (48, 38));
    let full = gema_jpx::decode(GRAD, &Default::default()).unwrap();
    let full = image::RgbImage::from_raw(full.width, full.height, full.samples).unwrap();
    let reference = image::imageops::resize(&full, 48, 38, image::imageops::FilterType::Lanczos3);
    let diff: u64 = out
        .as_raw()
        .iter()
        .zip(reference.as_raw())
        .map(|(a, b)| u64::from(a.abs_diff(*b)))
        .sum();
    let mean = diff as f64 / out.as_raw().len() as f64;
    assert!(mean < 6.0, "error medio {mean}");
}

#[test]
fn jpx_without_downsampling_keeps_full_size() {
    let input = jpx_pdf(GRAD, 400, 320, 600.0, dictionary! {});
    let opts = CompressOptions {
        downsample: false,
        ..screen()
    };
    let res = compress(&input, &opts).unwrap();
    assert_eq!(res.report.images[0].skip_reason, None);
    let (dict, _) = only_image(&res.output);
    assert_eq!(name(&dict, b"Filter"), b"DCTDecode");
    assert_eq!((int(&dict, b"Width"), int(&dict, b"Height")), (400, 320));
}

#[test]
fn jpx_gray_stays_gray() {
    let input = jpx_pdf(GRAY, 400, 320, 300.0, dictionary! {});
    let res = compress(&input, &screen()).unwrap();
    assert_eq!(res.report.images[0].skip_reason, None);
    let (dict, _) = only_image(&res.output);
    assert_eq!(name(&dict, b"Filter"), b"DCTDecode");
    assert_eq!(name(&dict, b"ColorSpace"), b"DeviceGray");
}

fn assert_cmyk_recompressed(input: &[u8]) {
    assert!(CMYK.len() < 30_000);
    let source = gema_jpx::decode(CMYK, &Default::default()).unwrap();
    assert_eq!(source.components, 4);
    for downsample in [false, true] {
        let opts = CompressOptions {
            downsample,
            ..screen()
        };
        let res = compress(input, &opts).unwrap();
        let stat = &res.report.images[0];
        assert_eq!(stat.skip_reason, None, "{stat:?}");
        assert_eq!(
            stat.action,
            if downsample {
                ImageAction::Downsampled
            } else {
                ImageAction::Recompressed
            },
            "{stat:?}"
        );
        assert!(res.output.len() < input.len());
        let (dict, bytes) = only_image(&res.output);
        assert_eq!(name(&dict, b"Filter"), b"DCTDecode");
        assert_eq!(name(&dict, b"ColorSpace"), b"DeviceRGB");
        assert_eq!(int(&dict, b"BitsPerComponent"), 8);
        assert!(bytes.len() < CMYK.len());
        let out = image::load_from_memory(&bytes).unwrap();
        assert_eq!(out.color(), image::ColorType::Rgb8);
        let out = out.to_rgb8();
        assert_eq!(
            out.dimensions(),
            if downsample { (48, 38) } else { (400, 320) }
        );
        for (x, sample) in [(128, [255u8, 0, 0, 0]), (288, [50, 100, 150, 40])] {
            // Referencia independiente: cmyk_to_rgb aplicada a mano,
            // round(255 * (1 - canal/255) * (1 - K/255)).
            let expected = [sample[0], sample[1], sample[2]].map(|channel| {
                (255.0 * (1.0 - f64::from(channel) / 255.0) * (1.0 - f64::from(sample[3]) / 255.0))
                    .round() as u8
            });
            let px = x * out.width() / 400;
            let py = 128 * out.height() / 320;
            let got = out.get_pixel(px, py).0;
            // A 48×38, el parche sufre además reducción por ondícula,
            // Lanczos y submuestreo JPEG 4:2:0; a tamaño completo, sólo JPEG.
            let tolerance = if downsample { 28 } else { 12 };
            for (actual, reference) in got.into_iter().zip(expected) {
                assert!(
                    actual.abs_diff(reference) <= tolerance,
                    "CMYK {sample:?}: RGB {got:?}, esperado {expected:?}, downsample={downsample}"
                );
            }
        }
    }
}

#[test]
fn jpx_cmyk_becomes_rgb_jpeg() {
    for extra in [
        dictionary! { "ColorSpace" => "DeviceCMYK", "BitsPerComponent" => 8 },
        dictionary! {}, // Sin /ColorSpace manda el codestream de cuatro componentes.
    ] {
        assert_cmyk_recompressed(&jpx_pdf(CMYK, 400, 320, 600.0, extra));
    }
}

#[test]
fn jpx_cmyk_fixture_matches_openjpeg() {
    let dir = std::env::temp_dir().join(format!("gema-compress-jpx-oracle-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join("cmyk.raw");
    let tool = std::env::var_os("OPJ_DECOMPRESS").unwrap_or_else(|| {
        if std::path::Path::new("/opt/homebrew/bin/opj_decompress").is_file() {
            "/opt/homebrew/bin/opj_decompress".into()
        } else {
            "opj_decompress".into()
        }
    });
    let result = std::process::Command::new(tool)
        .arg("-i")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/jpx-cmyk-400x320.j2k"
        ))
        .arg("-o")
        .arg(&out)
        .arg("-quiet")
        .output();
    if result
        .as_ref()
        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    {
        std::fs::remove_dir_all(&dir).unwrap();
        eprintln!("opj_decompress no está instalado: se omite el oráculo CMYK");
        return;
    }
    let result = result.unwrap();
    let planar = std::fs::read(&out);
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(result.status.success(), "opj_decompress: {result:?}");
    let planar = planar.unwrap();
    let decoded = gema_jpx::decode(CMYK, &Default::default()).unwrap();
    assert_eq!(
        (decoded.width, decoded.height, decoded.components),
        (400, 320, 4)
    );
    assert_eq!(planar.len(), decoded.samples.len());
    let pixels = 400 * 320;
    let mut worst = 0;
    for (i, sample) in decoded.samples.chunks_exact(4).enumerate() {
        for (c, value) in sample.iter().enumerate() {
            worst = worst.max(value.abs_diff(planar[c * pixels + i]));
        }
    }
    assert!(
        worst <= 1,
        "diferencia máxima CMYK frente a OpenJPEG: {worst}"
    );
}

#[test]
fn jpx_icc_cmyk_becomes_rgb_jpeg() {
    let input = jpx_pdf(CMYK, 400, 320, 600.0, dictionary! {});
    let mut doc = Document::load_mem(&input).unwrap();
    // Igual que Flate, ICCBased se interpreta por /N, sin gestión del perfil.
    let profile = doc.add_object(Stream::new(dictionary! { "N" => 4 }, vec![]));
    let color_space = doc.add_object(Object::Array(vec![
        Object::Name(b"ICCBased".to_vec()),
        profile.into(),
    ]));
    for object in doc.objects.values_mut() {
        if let Ok(stream) = object.as_stream_mut() {
            if stream.dict.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Image") {
                stream.dict.set("ColorSpace", color_space);
            }
        }
    }
    let mut input = Vec::new();
    doc.save_to(&mut input).unwrap();
    assert_cmyk_recompressed(&input);
}

#[test]
fn jpx_custom_mct_is_unsupported_and_kept() {
    let mut codestream = CMYK.to_vec();
    // COD (FF52): Lcod(2), Scod(1), progression(1), layers(2), MCT(1).
    let cod = codestream
        .windows(2)
        .position(|b| b == [0xff, 0x52])
        .unwrap();
    assert_eq!(codestream[cod + 8], 1);
    codestream[cod + 8] = 2;
    // La MCT personalizada sigue fuera del perfil, sin clasificarla Malformed.
    assert_eq!(
        gema_jpx::decode(&codestream, &Default::default()).unwrap_err(),
        gema_jpx::JpxError::Unsupported(gema_jpx::Feature::Mct)
    );
    let input = jpx_pdf(
        &codestream,
        400,
        320,
        600.0,
        dictionary! { "ColorSpace" => "DeviceCMYK" },
    );
    let res = compress(&input, &screen()).unwrap();
    let stat = &res.report.images[0];
    assert_eq!(stat.action, ImageAction::Skipped);
    assert_eq!(stat.skip_reason, Some(ImageSkipReason::Jpx));
    let (dict, bytes) = only_image(&res.output);
    assert_eq!(name(&dict, b"Filter"), b"JPXDecode");
    assert_eq!(bytes, codestream);
}

#[test]
fn jpx_cmyk_with_decode_or_mismatched_colorspace_is_kept() {
    for extra in [
        dictionary! {
            "ColorSpace" => "DeviceCMYK",
            "Decode" => vec![0.into(), 1.into(), 0.into(), 1.into(), 0.into(), 1.into(), 0.into(), 1.into()],
        },
        dictionary! { "ColorSpace" => "DeviceRGB" },
    ] {
        let input = jpx_pdf(CMYK, 400, 320, 600.0, extra);
        let res = compress(&input, &screen()).unwrap();
        let stat = &res.report.images[0];
        assert_eq!(stat.action, ImageAction::Skipped);
        assert_eq!(stat.skip_reason, Some(ImageSkipReason::Jpx));
        let (dict, bytes) = only_image(&res.output);
        assert_eq!(name(&dict, b"Filter"), b"JPXDecode");
        assert_eq!(bytes, CMYK);
    }
}

#[test]
fn jpx_out_of_profile_is_kept_with_reason() {
    let mut unsupported = REV53.to_vec();
    let cod = unsupported
        .windows(2)
        .position(|b| b == [0xff, 0x52])
        .unwrap();
    unsupported[cod + 5] = 5; // Progresión reservada, fuera de 0..=4.
    let input = jpx_pdf(&unsupported, 400, 320, 600.0, dictionary! {});
    let res = compress(&input, &screen()).unwrap();
    let stat = &res.report.images[0];
    assert_eq!(stat.action, ImageAction::Skipped);
    assert_eq!(stat.skip_reason, Some(ImageSkipReason::Jpx));
    let (dict, bytes) = only_image(&res.output);
    assert_eq!(name(&dict, b"Filter"), b"JPXDecode");
    assert_eq!(bytes, unsupported);
}

#[test]
fn jpx_reversible_becomes_downsampled_jpeg() {
    let input = jpx_pdf(REV53, 400, 320, 600.0, dictionary! {});
    let res = compress(&input, &screen()).unwrap();
    assert_eq!(res.report.images[0].skip_reason, None);
    assert_eq!(res.report.images[0].action, ImageAction::Downsampled);
    let (dict, _) = only_image(&res.output);
    assert_eq!(name(&dict, b"Filter"), b"DCTDecode");
    assert_eq!(name(&dict, b"ColorSpace"), b"DeviceRGB");
}

#[test]
fn jpx_with_dict_overrides_is_kept() {
    // Lo que el diccionario PDF cambia sobre el codestream (espacio de color no
    // compatible, /Decode, alfa en el codestream, dimensiones que no cuadran) no
    // lo modelamos: se conserva intacta.
    let cases = [
        (400, 320, dictionary! { "ColorSpace" => "DeviceCMYK" }),
        (
            400,
            320,
            dictionary! { "Decode" => vec![1.into(), 0.into(), 1.into(), 0.into(), 1.into(), 0.into()] },
        ),
        (400, 320, dictionary! { "SMaskInData" => 1 }),
        (
            400,
            320,
            dictionary! { "ColorSpace" => vec![Object::Name(b"Indexed".to_vec())] },
        ),
        (401, 320, dictionary! {}),
    ];
    for (w, h, extra) in cases {
        let input = jpx_pdf(GRAD, w, h, 600.0, extra.clone());
        let res = compress(&input, &screen()).unwrap();
        let stat = &res.report.images[0];
        assert_eq!(
            stat.skip_reason,
            Some(ImageSkipReason::Jpx),
            "{extra:?} {w}x{h}"
        );
        let (dict, bytes) = only_image(&res.output);
        assert_eq!(name(&dict, b"Filter"), b"JPXDecode");
        assert_eq!(bytes, GRAD);
    }
}

#[test]
fn jpx_rgb_colorspace_in_dict_is_accepted() {
    let input = jpx_pdf(
        GRAD,
        400,
        320,
        600.0,
        dictionary! { "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8 },
    );
    let res = compress(&input, &screen()).unwrap();
    assert_eq!(res.report.images[0].skip_reason, None);
}

#[test]
fn jpx_memory_limit_applies_to_the_reduced_image() {
    // Límite que ya admite la imagen (8 bytes por píxel, estimación de
    // `max_image_bytes`) pero no 20 por píxel a tamaño completo: a 600 dpi se
    // decodifica reducida, así que cabe.
    let input = jpx_pdf(GRAD, 400, 320, 600.0, dictionary! {});
    let opts = CompressOptions {
        max_image_bytes: Some(400 * 320 * 12),
        ..screen()
    };
    let res = compress(&input, &opts).unwrap();
    assert_eq!(res.report.images[0].skip_reason, None);
    assert_eq!(name(&only_image(&res.output).0, b"Filter"), b"DCTDecode");
}
