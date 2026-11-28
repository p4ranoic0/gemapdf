# gema-jpx

GemaPDF's own JPEG 2000 decoder, scoped to the profile that real scanners write
into PDFs. Pure Rust, `no_std` + `alloc`, no dependencies, no unsafe code.
Anything outside the profile returns `JpxError::Unsupported(Feature)` instead of
a guess, so a caller can keep the original image untouched.

`gema-compress` uses it to recompress `/JPXDecode` images like any other scan.

```rust
fn decode_samples(jp2: &[u8]) -> Result<Vec<u8>, gema_jpx::JpxError> {
    let image = gema_jpx::decode(jp2, &gema_jpx::DecodeOptions::default())?;
    // image.width, image.height, image.components (1 or 3)
    Ok(image.samples) // interleaved u8
}
```

`DecodeOptions::discard_levels` decodes at a reduced resolution
(`ceil(w / 2^n)` × `ceil(h / 2^n)`) by skipping the finest wavelet levels, and
`Limits` caps pixels and components before anything large is allocated.

## Profile

Decoded: JP2 boxes or a raw codestream; one or three unsigned 8-bit components
without subsampling; one tile; one quality layer; LRCP progression; maximal
precincts; 64×64 code-blocks, code-block style 0; irreversible 9/7 wavelet with
expounded scalar quantization; no ROI, SOP or EPH; ICT when there are three
components. Rejected with a specific `Feature`: the reversible 5/3 wavelet,
tiling, several layers, other progressions, precincts, code-block styles, ROI,
SOP/EPH markers, other bit depths and component counts.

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
compresses them with OpenJPEG and deletes the sources; only the `.jp2` files are
versioned. `examples/bench.rs` times decoding over a directory of `.jp2` files.

## License

MIT OR Apache-2.0, like the rest of GemaPDF.
