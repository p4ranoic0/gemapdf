//! Malformed input never panics; limits apply; decoded output is pinned so CI
//! (without OpenJPEG) still catches regressions. The pins were taken after
//! `oracle.rs` checked every fixture against `opj_decompress` (±1 per channel).
use gema_jpx::{decode, DecodeOptions, JpxError, Limits};
use std::time::Instant;

const GRAD: &[u8] = include_bytes!("fixtures/grad-257x131.jp2");

fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

#[test]
fn every_truncation_errors() {
    for end in 0..GRAD.len() {
        let start = Instant::now();
        let result = decode(&GRAD[..end], &DecodeOptions::default());
        assert!(result.is_err(), "corte en {end} decodificó");
        assert!(start.elapsed().as_secs_f64() < 1.0, "corte en {end} tardó");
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
