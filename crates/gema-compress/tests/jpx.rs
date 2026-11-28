//! `/JPXDecode` (JPEG 2000) en el pipeline de imágenes: las del perfil que
//! decodifica `gema-jpx` se recodifican a JPEG como cualquier escaneo; las demás
//! se conservan intactas con el motivo `jpx`.
use gema_compress::{compress, CompressOptions, ImageAction, ImageSkipReason, Profile};
use lopdf::{dictionary, Document, Object, Stream};

const GRAD: &[u8] = include_bytes!("fixtures/jpx-rgb-400x320.jp2");
const GRAY: &[u8] = include_bytes!("fixtures/jpx-gray-400x320.jp2");
const REV53: &[u8] = include_bytes!("fixtures/jpx-rev53-400x320.jp2");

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

#[test]
fn jpx_out_of_profile_is_kept_with_reason() {
    let input = jpx_pdf(REV53, 400, 320, 600.0, dictionary! {});
    let res = compress(&input, &screen()).unwrap();
    let stat = &res.report.images[0];
    assert_eq!(stat.action, ImageAction::Skipped);
    assert_eq!(stat.skip_reason, Some(ImageSkipReason::Jpx));
    let (dict, bytes) = only_image(&res.output);
    assert_eq!(name(&dict, b"Filter"), b"JPXDecode");
    assert_eq!(bytes, REV53);
}

#[test]
fn jpx_with_dict_overrides_is_kept() {
    // Lo que el diccionario PDF cambia sobre el codestream (espacio de color no
    // RGB/gris, /Decode, alfa en el codestream, dimensiones que no cuadran) no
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
