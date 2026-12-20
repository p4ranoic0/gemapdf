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
    (
        include_bytes!("../tests/fixtures/layers.jp2"),
        257,
        131,
        3,
        5,
    ),
    (
        include_bytes!("../tests/fixtures/rlcp-rgb.jp2"),
        257,
        131,
        3,
        5,
    ),
    (
        include_bytes!("../tests/fixtures/rlcp-cmyk.j2k"),
        257,
        131,
        4,
        5,
    ),
    (
        include_bytes!("../tests/fixtures/rpcl-layers.jp2"),
        257,
        131,
        3,
        5,
    ),
    (
        include_bytes!("../tests/fixtures/pcrl-layers.jp2"),
        257,
        131,
        3,
        5,
    ),
    (
        include_bytes!("../tests/fixtures/cprl-layers.jp2"),
        257,
        131,
        3,
        5,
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
    let bytes = include_bytes!("../tests/fixtures/sop.jp2");
    assert!(matches!(
        decode(bytes, &DecodeOptions::default()),
        Err(JpxError::Unsupported(Feature::SopEph))
    ));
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

// T.800 (08/2002), B.10.2, Figure B.12 and the NOTE on printed p.55:
// https://www.itu.int/rec/dologin_pub.asp?id=T-REC-T.800-200208-S%21%21PDF-E&lang=e&type=items
// Original array: [1,3,2,3,2,3; 2,2,1,4,3,2; 2,2,2,2,1,2].
// The NOTE explicitly gives 01111 -> q3(0,0)=1, 001 -> q3(1,0)=3,
// 101 -> q3(2,0)=2, with state shared between queries. No invented vector.
#[test]
fn tag_tree_example() {
    let mut tree = crate::tagtree::TagTree::new(6, 3).unwrap();
    let mut bits = crate::tier2::PacketBits::new(&[0x79, 0xa0]); // 01111 001 101 + padding
    assert!(tree.decode(0, 2, &mut bits).unwrap());
    assert_eq!(bits.bits_read(), 5);
    assert!(tree.decode(1, 4, &mut bits).unwrap());
    assert_eq!(bits.bits_read(), 8);
    assert!(tree.decode(2, 3, &mut bits).unwrap());
    assert_eq!(bits.bits_read(), 11);
    for (index, value) in [(0, 1), (1, 3), (2, 2)] {
        assert!(!tree.decode(index, value, &mut bits).unwrap());
        assert!(tree.decode(index, value + 1, &mut bits).unwrap());
    }
    assert_eq!(bits.bits_read(), 11);
}
fn area(x0: u32, y0: u32, x1: u32, y1: u32) -> u64 {
    u64::from(x1 - x0) * u64::from(y1 - y0)
}
#[test]
fn geometry_matches_dimensions() {
    use crate::geometry::{code_blocks, BandKind};
    for &(bytes, w, h, c, levels) in PROFILE {
        let hdr = parse_main_header(codestream(bytes).unwrap(), &Limits::default()).unwrap();
        for comp in 0..c {
            let bands = code_blocks(&hdr, hdr.siz.bounds(), comp, 0).unwrap();
            assert_eq!(bands.len(), 1 + 3 * usize::from(levels));
            let mut total = 0;
            for res in 0..=levels {
                let group: Vec<_> = bands.iter().filter(|b| b.resolution == res).collect();
                assert_eq!(group.len(), if res == 0 { 1 } else { 3 });
                for band in group {
                    assert_eq!(band.component, comp);
                    let band_area = area(band.x0, band.y0, band.x1, band.y1);
                    let mut sum = 0;
                    for block in &band.blocks {
                        assert!(
                            block.x0 >= band.x0
                                && block.y0 >= band.y0
                                && block.x1 <= band.x1
                                && block.y1 <= band.y1
                        );
                        assert!(block.x1 > block.x0 && block.x1 - block.x0 <= 64);
                        assert!(block.y1 > block.y0 && block.y1 - block.y0 <= 64);
                        sum += area(block.x0, block.y0, block.x1, block.y1);
                    }
                    assert_eq!(sum, band_area);
                    assert_eq!(
                        band.blocks.len() as u64,
                        u64::from(band.columns) * u64::from(band.rows)
                    );
                    total += band_area;
                }
            }
            assert_eq!(total, u64::from(w) * u64::from(h));
            if w == 257 {
                assert_eq!((bands[0].x1, bands[0].y1), (9, 5));
                let last = &bands[bands.len() - 3..];
                assert_eq!(
                    (&last[0].kind, last[0].x1, last[0].y1),
                    (&BandKind::Hl, 128, 66)
                );
                assert_eq!(
                    (&last[1].kind, last[1].x1, last[1].y1),
                    (&BandKind::Lh, 129, 65)
                );
                assert_eq!(
                    (&last[2].kind, last[2].x1, last[2].y1),
                    (&BandKind::Hh, 128, 65)
                );
            }
        }
    }
    // Five-level geometry on degenerate sizes, independent of OpenJPEG's -n restriction.
    let mut hdr = parse_main_header(codestream(PROFILE[0].0).unwrap(), &Limits::default()).unwrap();
    for w in [1, 65] {
        hdr.siz.width = w;
        hdr.siz.height = 1;
        let bands = code_blocks(&hdr, hdr.siz.bounds(), 0, 0).unwrap();
        assert_eq!(bands.len(), 16);
        assert!(bands
            .iter()
            .filter(|b| b.kind == BandKind::Lh || b.kind == BandKind::Hh)
            .all(|b| b.blocks.is_empty()));
        assert_eq!(
            bands
                .iter()
                .map(|b| area(b.x0, b.y0, b.x1, b.y1))
                .sum::<u64>(),
            u64::from(w)
        );
    }
}
#[test]
fn packets_consume_whole_tile() {
    use crate::{geometry::code_blocks, tier2::read_packets};
    for &(bytes, _, _, c, levels) in PROFILE {
        let raw = codestream(bytes).unwrap();
        let hdr = parse_main_header(raw, &Limits::default()).unwrap();
        let body = hdr.tiles[0].data(raw).unwrap();
        let body = body.as_ref();
        for discard in [0, 1, 2, 5].into_iter().filter(|&d| d <= levels) {
            let mut bands = Vec::new();
            for comp in 0..c {
                bands.extend(code_blocks(&hdr, hdr.siz.bounds(), comp, discard).unwrap());
            }
            assert_eq!(read_packets(body, &hdr, &mut bands).unwrap(), body.len());
            assert!(bands.iter().flat_map(|b| &b.blocks).any(|b| b.passes > 0));
            for band in &bands {
                for block in &band.blocks {
                    assert!(block.passes <= 109);
                    assert!(block.zero_bitplanes <= 37);
                    assert_eq!(block.data.is_empty(), block.passes == 0 || !band.retained);
                }
            }
            let retained_area: u64 = bands
                .iter()
                .filter(|b| b.retained)
                .map(|b| area(b.x0, b.y0, b.x1, b.y1))
                .sum();
            assert_eq!(
                retained_area,
                u64::from(hdr.siz.width.div_ceil(1 << discard))
                    * u64::from(hdr.siz.height.div_ceil(1 << discard))
                    * u64::from(c)
            );
        }
        let mut bands = Vec::new();
        for comp in 0..c {
            bands.extend(code_blocks(&hdr, hdr.siz.bounds(), comp, 0).unwrap());
        }
        assert!(read_packets(&body[..body.len() - 1], &hdr, &mut bands).is_err());
        let mut extra = body.to_vec();
        extra.push(0);
        assert!(read_packets(&extra, &hdr, &mut bands).is_err());
    }
}

#[test]
fn colr_approx_field_is_ignored() {
    // Same file as grad-257x131 with APPROX = 1, as the scanners in the corpus write it.
    let mut bytes = include_bytes!("../tests/fixtures/grad-257x131.jp2").to_vec();
    let at = bytes.windows(4).position(|w| w == b"colr").unwrap() + 6;
    assert_eq!(bytes[at], 0);
    bytes[at] = 1;
    let a = decode(&bytes, &DecodeOptions::default()).unwrap();
    let b = decode(
        include_bytes!("../tests/fixtures/grad-257x131.jp2"),
        &DecodeOptions::default(),
    )
    .unwrap();
    assert_eq!(a.samples, b.samples);
}

/// Synthetic JP2 wrapper around an OpenJPEG codestream; no colour conversion
/// or channel mapping. T.800 I.5.3 / T.801 M.11.7 (CMYK EnumCS=12).
fn colour_wrapper(raw: &[u8], w: u32, h: u32, components: u16, space: u32) -> Vec<u8> {
    fn boxed(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = ((body.len() + 8) as u32).to_be_bytes().to_vec();
        out.extend_from_slice(kind);
        out.extend_from_slice(body);
        out
    }
    let mut out = boxed(b"jP  ", &[13, 10, 135, 10]);
    out.extend(boxed(b"ftyp", b"jp2 \0\0\0\0jp2 "));
    let mut ihdr = h.to_be_bytes().to_vec();
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&components.to_be_bytes());
    ihdr.extend_from_slice(&[7, 7, 1, 0]); // 8 bits, JPEG 2000, UnkC=1, no IPR.
    let mut header = boxed(b"ihdr", &ihdr);
    let mut colr = alloc::vec![1, 2, 1]; // Enumerated, PREC=2, APPROX=1.
    colr.extend_from_slice(&space.to_be_bytes());
    header.extend(boxed(b"colr", &colr));
    out.extend(boxed(b"jp2h", &header));
    out.extend(boxed(b"jp2c", raw));
    out
}

#[test]
fn colour_metadata_preserves_gray_rgb_and_cmyk_samples() {
    for (bytes, w, h, components, space) in [
        (
            include_bytes!("../tests/fixtures/gray-200x100.jp2").as_slice(),
            200,
            100,
            1,
            17,
        ),
        (
            include_bytes!("../tests/fixtures/rlcp-rgb.jp2").as_slice(),
            257,
            131,
            3,
            16,
        ),
        (
            include_bytes!("../tests/fixtures/rlcp-cmyk.j2k").as_slice(),
            257,
            131,
            4,
            12,
        ),
    ] {
        let raw = codestream(bytes).unwrap();
        let wrapped = colour_wrapper(raw, w, h, components, space);
        assert_eq!(codestream(&wrapped).unwrap(), raw);
        for discard_levels in [0, 1, 2, 5] {
            let opts = DecodeOptions {
                discard_levels,
                ..Default::default()
            };
            assert_eq!(
                decode(&wrapped, &opts).unwrap().samples,
                decode(raw, &opts).unwrap().samples
            );
        }
    }
}

#[test]
fn unsupported_or_invalid_colour_metadata_stays_rejected() {
    let raw = include_bytes!("../tests/fixtures/rlcp-cmyk.j2k");
    let unsupported = colour_wrapper(raw, 257, 131, 4, 18); // sYCC is not modelled.
    assert_eq!(
        decode(&unsupported, &DecodeOptions::default()).unwrap_err(),
        JpxError::Unsupported(Feature::Colour)
    );
    let mut invalid = colour_wrapper(raw, 257, 131, 4, 12);
    let ihdr = invalid.windows(4).position(|w| w == b"ihdr").unwrap();
    invalid[ihdr + 16] = 2;
    assert_eq!(
        decode(&invalid, &DecodeOptions::default()).unwrap_err(),
        JpxError::Malformed("ihdr unknown colour flag")
    );
}

#[test]
fn tiled_parts_have_independent_bounds_and_global_pixel_limit() {
    let raw = include_bytes!("../tests/fixtures/parts-cmyk.j2k");
    let header = parse_main_header(raw, &Limits::default()).unwrap();
    assert_eq!((header.siz.columns, header.siz.rows), (4, 3));
    assert_eq!(header.tiles.len(), 12);
    for tile in &header.tiles {
        assert_eq!(tile.parts.len(), 6);
    }
    let last = header.tiles.last().unwrap().bounds;
    assert_eq!((last.x0, last.y0, last.x1, last.y1), (384, 256, 400, 320));
    let reduced = last.reduced(5);
    assert_eq!(
        (reduced.x0, reduced.y0, reduced.width(), reduced.height()),
        (12, 8, 1, 2)
    );
    let limits = Limits {
        max_pixels: 16_384,
        ..Default::default()
    };
    assert!(matches!(
        parse_main_header(raw, &limits),
        Err(JpxError::Limit("pixels"))
    ));
}

#[test]
fn last_tile_part_may_have_zero_psot_and_unknown_count() {
    let raw = include_bytes!("../tests/fixtures/parts-cmyk.j2k");
    let header = parse_main_header(raw, &Limits::default()).unwrap();
    let mut modified = raw.to_vec();
    for tile in &header.tiles {
        for part in &tile.parts {
            let sot = part.start - 14; // SOT (12 bytes), SOD (2 bytes).
            assert_eq!(&modified[sot..sot + 2], &[0xff, 0x90]);
            modified[sot + 11] = 0; // TNsot unknown until the stream ends.
            if part.end == raw.len() - 2 {
                modified[sot + 6..sot + 10].fill(0); // Psot=0 in the last part.
            }
        }
    }
    let expected = decode(raw, &DecodeOptions::default()).unwrap();
    let got = decode(&modified, &DecodeOptions::default()).unwrap();
    assert_eq!(got.samples, expected.samples);
}

#[test]
fn missing_duplicate_or_invalid_tile_parts_are_rejected() {
    let raw = include_bytes!("../tests/fixtures/parts-cmyk.j2k");
    let header = parse_main_header(raw, &Limits::default()).unwrap();
    let first = header.tiles[0].parts[0].start - 14;
    let second = header.tiles[0].parts[1].start - 14;
    for (index, value, expected) in [
        (first + 10, 1, "tile-part order"),
        (second + 10, 0, "tile-part order"),
        (first + 5, 12, "tile index"),
        (first + 11, 1, "tile-part count"),
    ] {
        let mut modified = raw.to_vec();
        modified[index] = value;
        assert!(
            matches!(parse_main_header(&modified, &Limits::default()), Err(JpxError::Malformed(message)) if message == expected)
        );
    }
    let mut missing = raw.to_vec();
    for part in &header.tiles[0].parts {
        missing[part.start - 3] = 7;
    }
    assert!(matches!(
        parse_main_header(&missing, &Limits::default()),
        Err(JpxError::Malformed("missing tile-parts"))
    ));
    let mut early_zero = raw.to_vec();
    early_zero[first + 6..first + 10].fill(0);
    assert!(parse_main_header(&early_zero, &Limits::default()).is_err());
}
