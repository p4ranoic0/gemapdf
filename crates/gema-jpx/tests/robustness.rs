//! Malformed input never panics; limits apply; decoded output is pinned so CI
//! (without OpenJPEG) still catches regressions. The pins were taken after
//! `oracle.rs` checked every fixture against `opj_decompress` (±1 per channel).
use gema_jpx::{decode, DecodeOptions, JpxError, Limits};
use std::time::Instant;

const GRAD: &[u8] = include_bytes!("fixtures/grad-257x131.jp2");
const LAYERS: &[u8] = include_bytes!("fixtures/rlcp-rgb.jp2");
const TILES: &[u8] = include_bytes!("fixtures/parts-cmyk.j2k");

fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

#[test]
fn every_truncation_errors() {
    for fixture in [GRAD, TILES] {
        for end in 0..fixture.len() {
            let start = Instant::now();
            let result = decode(&fixture[..end], &DecodeOptions::default());
            assert!(result.is_err(), "corte en {end} decodificó");
            assert!(start.elapsed().as_secs_f64() < 1.0, "corte en {end} tardó");
        }
    }
}

#[test]
fn bit_flips_never_panic() {
    let mut seed = 0x9e37_79b9u32;
    for _ in 0..500 {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        let mut bytes = GRAD.to_vec();
        let at = seed as usize % bytes.len();
        bytes[at] ^= 1 << (seed >> 28 & 7);
        let _ = decode(&bytes, &DecodeOptions::default());
    }
    let mut opts = DecodeOptions::default();
    opts.limits.max_pixels = 1 << 20;
    for _ in 0..200 {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        let mut bytes = TILES.to_vec();
        let at = seed as usize % bytes.len();
        bytes[at] ^= 1 << (seed >> 28 & 7);
        let _ = decode(&bytes, &opts);
    }
}

#[test]
fn limits_apply() {
    let opts = DecodeOptions {
        limits: Limits {
            max_pixels: 1000,
            ..Limits::default()
        },
        ..Default::default()
    };
    assert!(matches!(decode(GRAD, &opts), Err(JpxError::Limit(_))));
    let mut opts = DecodeOptions::default();
    assert!(decode(LAYERS, &opts).is_ok());
    // The complete 400x320 image exceeds the limit although each tile fits.
    opts.limits.max_pixels = 128 * 128;
    assert_eq!(decode(TILES, &opts).unwrap_err(), JpxError::Limit("pixels"));
    opts.limits.max_pixels = 400 * 320;
    assert!(decode(TILES, &opts).is_ok());
}

#[test]
fn invalid_and_unsupported_layer_headers_are_distinct() {
    let mut bytes = LAYERS.to_vec();
    let cod = bytes.windows(2).position(|b| b == [0xff, 0x52]).unwrap();
    bytes[cod + 6..cod + 8].copy_from_slice(&0u16.to_be_bytes());
    assert_eq!(
        decode(&bytes, &DecodeOptions::default()).unwrap_err(),
        JpxError::Malformed("zero layers")
    );
    bytes[cod + 6..cod + 8].copy_from_slice(&257u16.to_be_bytes());
    assert_eq!(
        decode(&bytes, &DecodeOptions::default()).unwrap_err(),
        JpxError::Limit("layers")
    );
    bytes[cod + 6..cod + 8].copy_from_slice(&6u16.to_be_bytes());
    bytes[cod + 5] = 5;
    assert_eq!(
        decode(&bytes, &DecodeOptions::default()).unwrap_err(),
        JpxError::Unsupported(gema_jpx::Feature::Progression)
    );
}

#[test]
fn degenerate_reconstruction_is_unsupported_but_empty_reduced_tiles_are_allowed() {
    let fixture = include_bytes!("fixtures/singletons-rev.jp2");
    assert!(matches!(
        decode(fixture, &DecodeOptions::default()),
        Err(JpxError::Unsupported(
            gema_jpx::Feature::DecompositionLevels
        ))
    ));
    let opts = DecodeOptions {
        discard_levels: 5,
        ..Default::default()
    };
    let image = decode(fixture, &opts).unwrap();
    assert_eq!(image.samples.len(), 13 * 10 * 3);
    assert_eq!(fnv(&image.samples), 0x0179_927e_0f63_b4bc);
}

#[test]
fn decoded_output_is_pinned() {
    for (name, bytes, pin) in [
        ("grad-257x131", GRAD, PIN_GRAD),
        (
            "text-640x480",
            include_bytes!("fixtures/text-640x480.jp2").as_slice(),
            PIN_TEXT,
        ),
        (
            "gray-200x100",
            include_bytes!("fixtures/gray-200x100.jp2").as_slice(),
            PIN_GRAY,
        ),
        (
            "layers",
            include_bytes!("fixtures/layers.jp2").as_slice(),
            0xc687_b2e9_512d_27f2,
        ),
        ("rlcp-rgb", LAYERS, 0xd7ce_9ed6_e5c6_3e4f),
        (
            "rlcp-cmyk",
            include_bytes!("fixtures/rlcp-cmyk.j2k").as_slice(),
            0xfaf3_653a_0b8d_4e03,
        ),
        (
            "rpcl-layers",
            include_bytes!("fixtures/rpcl-layers.jp2").as_slice(),
            0xc687_b2e9_512d_27f2,
        ),
        (
            "pcrl-layers",
            include_bytes!("fixtures/pcrl-layers.jp2").as_slice(),
            0xc687_b2e9_512d_27f2,
        ),
        (
            "cprl-layers",
            include_bytes!("fixtures/cprl-layers.jp2").as_slice(),
            0xc687_b2e9_512d_27f2,
        ),
        (
            "tiles-rgb",
            include_bytes!("fixtures/tiles-rgb.jp2").as_slice(),
            0xd632_bf4e_bc3d_3df5,
        ),
        (
            "parts-rgb",
            include_bytes!("fixtures/parts-rgb.jp2").as_slice(),
            0xd5b4_b343_8ac3_3912,
        ),
        ("parts-cmyk", TILES, 0xf34b_790c_33e8_2328),
        (
            "parts-cmyk-32",
            include_bytes!("fixtures/parts-cmyk-32.j2k").as_slice(),
            0x9d4a_4aaa_b020_7b8d,
        ),
        (
            "shifted-tiles-rgb",
            include_bytes!("fixtures/shifted-tiles-rgb.jp2").as_slice(),
            0xb1f7_97e5_9e8a_65e0,
        ),
        (
            "odd-tiles-rgb",
            include_bytes!("fixtures/odd-tiles-rgb.jp2").as_slice(),
            0xe794_b8eb_e28a_7dd1,
        ),
        (
            "parts-rgb-rev",
            include_bytes!("fixtures/parts-rgb-rev.jp2").as_slice(),
            0xc9bb_ed47_3706_6c14,
        ),
        (
            "parts-cmyk-rev",
            include_bytes!("fixtures/parts-cmyk-rev.j2k").as_slice(),
            0xd667_ff18_4df5_e220,
        ),
    ] {
        let image = decode(bytes, &DecodeOptions::default()).unwrap();
        assert_eq!(
            fnv(&image.samples),
            pin,
            "{name}: {:#x}",
            fnv(&image.samples)
        );
    }
}

const PIN_GRAD: u64 = 0x3463e7cd351e7920;
const PIN_TEXT: u64 = 0xa5c52e45d9175228;
const PIN_GRAY: u64 = 0xbae3cb57d8aadc26;

#[test]
fn tiled_reduced_output_is_pinned() {
    for (fixture, discard, dimensions, pin) in [
        (TILES, 5, (13, 10, 4), 0x2059_e7a8_56a8_c9ea),
        (
            include_bytes!("fixtures/parts-cmyk-32.j2k").as_slice(),
            2,
            (100, 80, 4),
            0x5977_4372_a7a0_6c1d,
        ),
        (
            include_bytes!("fixtures/odd-tiles-rgb.jp2").as_slice(),
            5,
            (12, 10, 3),
            0x9039_5b14_ba8b_4d1d,
        ),
        (
            include_bytes!("fixtures/shifted-tiles-rgb.jp2").as_slice(),
            5,
            (12, 10, 3),
            0x4094_bdbb_5fc9_b439,
        ),
        (
            include_bytes!("fixtures/parts-rgb-rev.jp2").as_slice(),
            2,
            (100, 80, 3),
            0x5ace_0cbd_575c_4497,
        ),
        (
            include_bytes!("fixtures/parts-cmyk-rev.j2k").as_slice(),
            5,
            (13, 10, 4),
            0xe110_816d_50c6_14d0,
        ),
    ] {
        let opts = DecodeOptions {
            discard_levels: discard,
            ..Default::default()
        };
        let image = decode(fixture, &opts).unwrap();
        assert_eq!((image.width, image.height, image.components), dimensions);
        assert_eq!(fnv(&image.samples), pin);
    }
}

#[test]
fn unaligned_spatial_progressions_are_unsupported() {
    for progression in [3, 4] {
        let mut bytes = include_bytes!("fixtures/odd-tiles-rgb.jp2").to_vec();
        let cod = bytes.windows(2).position(|b| b == [0xff, 0x52]).unwrap();
        bytes[cod + 5] = progression;
        assert!(matches!(
            decode(&bytes, &DecodeOptions::default()),
            Err(JpxError::Unsupported(gema_jpx::Feature::Progression))
        ));
    }
}

/// Codestream sin datos comprimidos en el que cada bloque de 64×64 declara
/// `passes` pasadas: el trabajo crece con el área, no con el archivo.
fn empty_blocks(side: u32, passes: u32) -> Vec<u8> {
    let mut out = vec![0xff, 0x4f, 0xff, 0x51, 0, 41, 0, 0];
    for v in [side, side, 0, 0, side, side, 0, 0] {
        out.extend(v.to_be_bytes());
    }
    out.extend([0, 1, 7, 1, 1]); // un componente de 8 bits
    out.extend([0xff, 0x52, 0, 12, 0, 0, 0, 1, 0, 0, 4, 4, 0, 1]); // sin niveles, 5/3
    out.extend([0xff, 0x5c, 0, 4, 1 << 5, 29 << 3]); // 29 planos de bits

    let (mut bits, blocks) = (vec![1u8], side / 64);
    let mut push = |value: u32, n: u32| bits.extend((0..n).rev().map(|i| (value >> i & 1) as u8));
    for y in 0..blocks {
        for x in 0..blocks {
            // Nodos nuevos de cada árbol de etiquetas, todos con valor 0.
            let nodes = 1 + (x | y | blocks).trailing_zeros();
            push(u32::MAX, 2 * nodes);
            push(0b1111_11111, 9);
            push(passes - 37, 7);
            push(0, 1 + 3 + passes.ilog2()); // Lblock igual, longitud 0
        }
    }
    let mut body: Vec<u8> = Vec::new();
    let mut bits = bits.into_iter().peekable();
    while bits.peek().is_some() {
        // Tras un FF se intercala un bit 0.
        let n = if body.last() == Some(&0xff) { 7 } else { 8 };
        body.push((0..n).fold(0, |byte, _| byte << 1 | bits.next().unwrap_or(0)));
    }
    if body.last() == Some(&0xff) {
        body.push(0);
    }
    out.extend([0xff, 0x90, 0, 10, 0, 0]);
    out.extend((body.len() as u32 + 14).to_be_bytes());
    out.extend([0, 1, 0xff, 0x93]);
    out.extend(body);
    out.extend([0xff, 0xd9]);
    out
}

#[test]
fn declared_passes_without_data_do_not_buy_minutes_of_work() {
    // Pequeño: el codestream es válido y se decodifica.
    let small = decode(&empty_blocks(512, 85), &DecodeOptions::default()).unwrap();
    assert_eq!((small.width, small.height), (512, 512));
    let huge = empty_blocks(8192, 85);
    assert!(huge.len() < 100_000);
    assert_eq!(
        decode(&huge, &DecodeOptions::default()).map(|image| image.width),
        Err(JpxError::Limit("coding passes"))
    );
}
