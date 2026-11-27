use crate::{boxes::codestream, markers::parse_main_header, *};
const PROFILE: &[(&[u8], u32, u32, u8, u8)] = &[
    (
        include_bytes!("../tests/fixtures/grad-257x131.jp2"),
        257,
        131,
        3,
        5,
    ),
    (
        include_bytes!("../tests/fixtures/text-640x480.jp2"),
        640,
        480,
        3,
        5,
    ),
    (
        include_bytes!("../tests/fixtures/gray-200x100.jp2"),
        200,
        100,
        1,
        5,
    ),
    (include_bytes!("../tests/fixtures/tiny-1x1.jp2"), 1, 1, 3, 0),
    (
        include_bytes!("../tests/fixtures/wide-65x1.jp2"),
        65,
        1,
        3,
        0,
    ),
];
#[test]
fn parses_siz_cod_qcd_of_profile_fixtures() {
    for &(bytes, w, h, c, levels) in PROFILE {
        let hdr = parse_main_header(codestream(bytes).unwrap(), &Limits::default()).unwrap();
        assert_eq!(
            (hdr.siz.width, hdr.siz.height, hdr.siz.components),
            (w, h, c)
        );
        assert_eq!(
            (
                hdr.cod.levels,
                hdr.cod.block_width,
                hdr.cod.block_height,
                hdr.cod.wavelet
            ),
            (levels, 64, 64, 0)
        );
        assert_eq!(hdr.qcd, 2);
    }
}
#[test]
fn out_of_profile_is_unsupported() {
    for (bytes, feature) in [
        (
            include_bytes!("../tests/fixtures/rev53.jp2").as_slice(),
            Feature::Wavelet,
        ),
        (
            include_bytes!("../tests/fixtures/tiles.jp2").as_slice(),
            Feature::Tiles,
        ),
        (
            include_bytes!("../tests/fixtures/layers.jp2").as_slice(),
            Feature::Layers,
        ),
        (
            include_bytes!("../tests/fixtures/rpcl.jp2").as_slice(),
            Feature::Progression,
        ),
        (
            include_bytes!("../tests/fixtures/sop.jp2").as_slice(),
            Feature::SopEph,
        ),
    ] {
        assert_eq!(
            decode(bytes, &DecodeOptions::default()).unwrap_err(),
            JpxError::Unsupported(feature)
        );
    }
}
#[test]
fn raw_codestream_and_jp2_both_accepted() {
    for &(bytes, w, h, _, _) in PROFILE {
        let raw = codestream(bytes).unwrap();
        assert!(raw.starts_with(&[0xff, 0x4f]));
        assert_eq!(codestream(raw).unwrap(), raw);
        let hdr = parse_main_header(raw, &Limits::default()).unwrap();
        assert_eq!((hdr.siz.width, hdr.siz.height), (w, h));
    }
}
#[test]
fn truncated_headers_error() {
    for &(bytes, _, _, _, _) in PROFILE {
        let raw_start = bytes.windows(2).position(|b| b == [0xff, 0x4f]).unwrap();
        for data in [bytes, &bytes[raw_start..]] {
            for end in 0..200.min(data.len()) {
                assert!(
                    codestream(&data[..end])
                        .and_then(|b| parse_main_header(b, &Limits::default()))
                        .is_err(),
                    "prefix {end}"
                );
            }
        }
    }
}
