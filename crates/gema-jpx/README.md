# gema-jpx

GemaPDF's own JPEG 2000 decoder, scoped to the profile that real scanners write
into PDFs. Pure Rust, `no_std` + `alloc`, no dependencies, no unsafe code.
Anything outside the profile returns `JpxError::Unsupported(Feature)` instead of
a guess, so a caller can keep the original image untouched.

`gema-compress` uses it to recompress `/JPXDecode` images like any other scan.

```rust
fn decode_samples(jp2: &[u8]) -> Result<Vec<u8>, gema_jpx::JpxError> {
    let image = gema_jpx::decode(jp2, &gema_jpx::DecodeOptions::default())?;
    // image.width, image.height, image.components (1, 3 or 4)
    Ok(image.samples) // interleaved u8
}
```

`DecodeOptions::discard_levels` decodes at a reduced resolution
(each absolute bound rounded up after division by `2^n`) by skipping the
finest wavelet levels, and
`Limits` caps pixels, components and quality layers before anything large is
allocated (by default: 100 million pixels for the whole image, four components,
256 layers and 65,535 tiles). Tile working buffers are released between tiles.

## Profile

Decoded: JP2 boxes or a raw codestream; one or at least three unsigned 8-bit
components without subsampling; tile grids with clipped boundaries and ordered
tile-parts (including final `Psot=0`); multiple quality layers. LRCP, RLCP and
RPCL support arbitrary tile origins. PCRL and CPRL require tile origins aligned
to the wavelet resolution grid. Each tile/resolution must have one maximal
precinct. Code-block dimensions are 32 or 64 per axis, with style 0. Both 9/7
with scalar-expounded quantization and 5/3 without quantization are supported.

Rejected with a specific `Feature`: more than five decomposition levels,
reconstruction from an empty lowest resolution, tile-header coding overrides,
progression changes (POC), multiple precincts, other code-block sizes or styles,
ROI, SOP/EPH markers, other bit depths and component counts. A tile empty at the
requested reduction is allowed and contributes no output samples.

MCT, when enabled with three or more components, transforms only the first
three; additional channels are preserved. The caller interprets the resulting
samples using the PDF color space; JP2 color boxes are limited to a single
enumerated RGB, grayscale or CMYK specification, without alpha. Advisory
unknown-colour, precedence and approximation fields do not alter the samples.
The transform is ICT for 9/7 or RCT for 5/3, applied independently per tile.

## Verification

- Against OpenJPEG 2.5.4 the output differs by at most 1 per channel on every
  fixture and on every discard level tested (`tests/oracle.rs`, skipped when
  `opj_decompress` is not installed), and on 65 JPX images taken from real
  scanned documents (`tests/corpus.rs`, `#[ignore]`, private data).
- In CI, without OpenJPEG, `tests/robustness.rs` pins the decoded output and
  checks that every truncation is an error, that random bit flips never panic,
  and that limits apply. A `cargo-fuzz` target (`jpx_decode`) runs daily.
- The MQ decoder is round-tripped against the reference encoder of T.800 C.2,
  and the tag-tree decoder is checked against the example of T.800 B.10.2.

`tests/fixtures/make.sh` creates synthetic PNM sources in a temporary directory,
compresses them with OpenJPEG and deletes the sources; only `.jp2`/`.j2k` files are
versioned. `examples/bench.rs` times decoding over a directory of `.jp2` files.

## License

MIT OR Apache-2.0, like the rest of GemaPDF.
