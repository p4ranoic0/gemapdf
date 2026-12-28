# GemaPDF reference

The details behind the [README](../README.md): what the engine does and leaves
alone, every option, the JSON report and the API guarantees.

- [What the engine does](#what-the-engine-does)
- [Compression options](#compression-options)
- [CLI profiles and signature policies](#cli-profiles-and-signature-policies)
- [WebAssembly](#webassembly)
- [JSON report](#json-report)
- [API stability](#api-stability)
- [Regression benchmarking](#regression-benchmarking)

## What the engine does

GemaPDF compresses the *images* inside a PDF — that's where nearly all the
recoverable size lives in real-world documents (scans, reports, forms). Its
pipeline:

- a CTM-based effective-DPI downsampler (the target DPI comes from the profile
  or from `image_dpi`);
- decoding of DCT (JPEG), FlateDecode (PNG/TIFF predictors, `ASCIIHex`,
  `ASCII85`, `RunLength`) and, since 0.12.0, `/JPXDecode` images in the scanner
  profile covered by `gema-jpx`; `Indexed`, `ICCBased` and `DeviceCMYK` color
  spaces are supported;
- JPEG re-encoding, with gray sources kept as single-channel luma and separate
  `transcode_dpi`/`transcode_quality` knobs for scans that arrive lossless;
- Flate recompression of non-image streams (`recompress_streams`) and
  object/xref-stream packing on save.

Two opt-ins reach beyond image data, both off by default so that default output
does not change:

- `dedupe_images` collapses byte-identical image XObjects whose render semantics
  match (since 0.8.2 the comparison is by resolved value);
- `subset_fonts` (since 0.8.0, extended in 0.8.1) shrinks embedded TrueType
  `CIDFontType2` programs while keeping their glyph IDs, so text positions and
  extraction are unchanged. Fonts reachable from `/AcroForm/DR`, `/DA` or
  unresolved resources are left untouched.

Without those flags fonts, glyph outlines and page content streams are not
modified.

Compression figures depend heavily on the document: scans with high-DPI
rasters shrink a lot, text-only PDFs hardly at all. The reduction numbers
published so far were measured on a private corpus of real documents and are
historical, not a statement about the current release: v1 (2026-06-29, 31 PDFs)
gave 3.7-8.1% reduction, and v2.0 (2026-07-05, 37 PDFs, `ebook`) a global
output/input ratio of 64.7%; see [`docs/USAGE-ANALYSIS.md`](USAGE-ANALYSIS.md)
and [`docs/USAGE-ANALYSIS-v2.md`](USAGE-ANALYSIS-v2.md). For figures anyone can
reproduce, see the [public benchmark](BENCHMARK.md).

- **Visible signature preservation:** `SignaturePolicy::Flatten` is the product
  default. It embeds visible signatures and seals into page content so they
  remain visible in the compressed PDF; cryptographic validity is lost because
  the document changes. `SignaturePolicy::Strict` is available explicitly when
  validity matters: it returns a signed PDF byte-for-byte unchanged and reports
  the requested transformation as blocked.
- **SMask (soft-mask) preservation:** images with an attached transparency
  mask (`/SMask`) are left untouched rather than recompressed, since
  recompressing the color data without also handling the mask would either
  discard the alpha channel or orphan the mask XObject.

What it doesn't do yet — CCITT/JBIG2 decoding (those images stay `Skipped`),
JPEG 2000 outside the scanner profile that `gema-jpx` covers, a document-level
JBIG2 symbol dictionary for repeated letterheads/stamps, Form XObject DPI recursion —
is tracked honestly in
[`TODO-v2.md`](../TODO-v2.md). Perceptual (JND) quality selection is available as
an experimental, native-only CLI feature via `--quality-target`. The fuller
design rationale
(why DPI and codec choice are the two big levers, and what the v2.1
"high-compression" native-only mode looks like) is in
[`docs/V2-DESIGN.md`](V2-DESIGN.md).

## Compression options

`CompressOptions` lets you override the per-profile defaults
(`image_dpi`, `jpeg_quality`, and `transcode_dpi`/`transcode_quality` for
lossless scans), choose the signature policy
(`SignaturePolicy::Flatten` — the default —, `Strict`, or the advanced
`Ignore` policy), and toggle
`downsample`/`recompress_streams`/`remove_metadata` (`/PieceInfo` is removed
even with `remove_metadata: false`). The opt-in
`dedupe_images` flag collapses byte-identical image XObjects when their render
semantics match; signature/seal images and transparency masks are excluded. The
opt-in `subset_fonts` flag subsets embedded TrueType CID fonts, keeping glyph IDs.
The opt-in `grayscale: true` option converts eligible color image XObjects to
rounded luma (`0.30 R + 0.59 G + 0.11 B`) at the same dimensions as color output.
Text and vectors keep their colors. Color images that color mode would keep
unchanged stay byte-identical and remain in color (`kept_original`); signature/seal images,
masks, inline images and unsupported encodings may also remain in color.
`Warning::Grayscale` reports converted images, residual reasons and pages, and
oversize versus the color candidate. F10 or a strict-signature return reports
`applied: false` and zero counters. The default is `false`.

See
`crates/gema-compress/src/options.rs` for the full set and their profile
defaults (Screen 72dpi/q40, Ebook 150dpi/q65, Printer 300dpi/q80).

Native callers that process untrusted or very large PDFs can bound image work
with `max_memory_bytes`, `max_parallel_images`, and `max_image_bytes`, and can
reject whole documents with `max_pages`, `max_objects`, or
`max_total_work_bytes`. `max_stream_bytes` controls the per-stream inflation
ceiling; streams above it are preserved and reported instead of rejecting the
document. The document-wide limits and cancellation control are currently core
API features; the CLI does not expose flags for them. The WASM binding uses a
256 MiB scheduling budget by default because its image loop is serial.

For progress reporting during a long compression, use
`compress_with_progress(&input, &opts, &mut |phase| { .. })`, which calls
back with `Phase::{Analyzing, OptimizingImages { done, total }, Rewriting, Done}`.

Callers that also need cancellation can implement `CancelSignal` and pass it to
`compress_with_control(&input, &opts, &mut |phase| { .. }, &cancel)`. The signal
is checked cooperatively between phases and image batches, never midway through
encoding an image. Cancellation returns `GemaError::Cancelled`; no partial
output is returned as a successful result.

## CLI profiles and signature policies

Profiles: `screen` | `ebook` | `printer` | `custom` (default `ebook`; `custom`
takes Ebook's base values and expects `--image-dpi` / `--jpeg-quality` on top).
Signature policies: `flatten` (default, preserves the visible appearance) |
`strict` (returns signed PDFs unchanged) | `ignore`. Both sets are parsed by
`gema-compress` itself (`Profile: FromStr`, `SignaturePolicy: FromStr`), so the CLI
and the WASM binding accept exactly the same names.

## WebAssembly

### Building it yourself

Build the WASM package:

```sh
cd crates/gema-wasm
wasm-pack build --target web
wasm-pack build --target web --out-dir pkg-compress --out-name gema_wasm_compress -- --no-default-features --features compress
wasm-pack build --target web --out-dir pkg-edit --out-name gema_wasm_edit -- --no-default-features --features edit
```

Bundle sizes at 0.14.14 (raw / `gzip -9`): complete 2,243,921 / 870,614 bytes, compression only 1,539,586 / 610,863 bytes, editing only 1,345,289 / 529,685 bytes. Import the partial ones with `import init, { compress } from "gema-wasm/compress"` or `import init, { arrange_pages } from "gema-wasm/edit"` (npm package). The default `gema-wasm` import keeps the complete API; crate builds require at least one of the `compress` or `edit` features (both enabled by default).

**If you consume `gema-wasm` as a crate from crates.io and build for
`wasm32-unknown-unknown`, you must set this rustflag yourself**, in your own
`.cargo/config.toml`:

```toml
[target.wasm32-unknown-unknown]
rustflags = ['--cfg', 'getrandom_backend="wasm_js"']
```

`getrandom` reaches the tree through `lopdf -> rand` and requires an explicit
backend on that target; enabling its `wasm_js` feature alone is not enough.
The published crate ships its own `.cargo/config.toml` with this flag, but that
does **not** help you: Cargo discovers configuration from the directory it is
invoked in and from your workspace root, never from a dependency's source
directory. Without the flag the build fails inside `getrandom`, with an error
that never mentions GemaPDF.

### Reports and other calls

Reports include `has_scanned_pages`, a conservative estimate that becomes true
when at least one large raster covers most of a page with little painted text.
It is detection metadata, not an OCR result. Skipped images include a typed
`skip_reason`, while `image_skip_summary` aggregates image counts and input
bytes by reason so unsupported-format opportunities can be measured directly.

There's also a plain `compress(input, profile)` (returns just the output
bytes, no report/options/progress — kept for a simpler v1-style call) and
`analyze(input)` (inspects a PDF without compressing it, e.g. to show page
count and signature status before the user commits to compressing).

The WASM options also accept `grayscale: true`, with the same image-only
conversion and residual reporting as the Rust API and CLI, and `subset_fonts`
(see above).

### Editing calls

`remove_text_glyphs(input, regions)` erases the glyphs that touch each region
(`{ id, page, x, y, width, height }`, in PDF points from the bottom left) and
returns `{ output, report }`. It is not a redaction primitive: the report lists
what may survive elsewhere in the file.

`redact_text_regions(input, regions)` takes the same regions and returns
`{ output, pages }`. Each page is all or nothing: `redacted`, or `needs_raster`
when something under the region is not text it can remove safely. Pages marked
`needs_raster` come back untouched, so the caller has to rasterize them.
Redaction covers the page only: text repeated in annotations outside the region,
named destinations, page labels, JavaScript or structure IDs stays in the file.

`list_images(input)` and `edit_images(input, edits)` move, resize or delete
images already drawn on a page without re-encoding them. The bytes of a deleted
image leave the file when nothing else uses them.

`replace_text_glyphs(input, replacements)` swaps text inside regions of a page's
content stream and returns `{ output, report }`; like `remove_text_glyphs`, it
is not a redaction primitive.

`decrypt(input, password)` returns a password-protected PDF without its
encryption. It throws `wrong password` when the password does not open the file.

`encrypt(input, password)` returns the PDF encrypted with AES-256 (PDF 2.0), with
`password` required to open it and no usage restrictions. It throws
`the document is encrypted` if it already was, and `invalid password: …` when the
password is empty, longer than 127 bytes, or has characters that PDF readers
interpret differently (such as `º` or emoji). `ñ` and accents are accepted, but
Apple's PDFKit does not open any PDF with a non-ASCII password. The file is
rewritten, so digital signatures stop validating; their visible image stays.

`arrange_pages(input, plan)` keeps, orders and rotates pages of one document:
`plan` is an array of `{ source, rotate? }` (0-based page index; `"r0"`,
`"r90"`, `"r180"` or `"r270"`, added to the current rotation). It returns
`{ output, report }`; the report counts outline items, links, named destinations
and form fields affected by dropped pages, and whether page labels and the
structure tree were kept. Plans with repeated or out-of-range pages throw.

## JSON report

`gema compress --json` and `gema analyze --json` print the report to stdout as
JSON. The WASM binding emits this same versioned schema since 0.4.0. Human
output stays the default.

With `--grayscale`, a warning with `kind: "grayscale"` carries a `grayscale`
object containing `applied`, `converted_images`, `oversize_images`,
`oversize_bytes`, `residual_images`, `residual_pages`, and `residual_reasons`.
Reasons and page numbers are sorted and unique. With grayscale off, that payload
is absent and the existing report shape is preserved.

Add `--json-images` to `compress` for a per-image `images.detail` array. It is
opt-in because `object_id` refers to the *input* document.

```json
{
  "report_schema_version": 1,
  "input": {
    "bytes": 7917380,
    "pages": 113
  },
  "output": {
    "bytes": 7872133,
    "ratio": 0.9942851
  },
  "document": {
    "is_signed": false,
    "has_scanned_pages": true,
    "signature_policy": "flatten",
    "flattened_signatures": 0,
    "visual_appearance_preserved": true,
    "cryptographic_validity_preserved": true,
    "operation_blocked": false,
    "document_modified": false
  },
  "images": {
    "total": 162,
    "by_action": {
      "recompressed": 3,
      "downsampled": 0,
      "kept": 74,
      "skipped": 0,
      "preserved": 85
    },
    "deduplicated": 0,
    "deduplicated_bytes": 0,
    "skipped_by_reason": []
  },
  "warnings": [
    {
      "kind": "other",
      "message": "85 firma(s)/sello(s) preservados sin recomprimir"
    }
  ]
}
```

`analyze --json` emits the same shape, but without the `output` key or per-image
statistics, because it does not compress anything.

`report_schema_version` only increases when the JSON stops being backward
compatible — a key renamed, removed, or retyped. **Adding** a key or an enum
variant does not bump it, so consumers must ignore unknown keys. `warnings[].kind`
is the stable discriminant; `warnings[].message` is prose and may be reworded.

## API stability

The supported surface is what `gema-compress` re-exports; implementation modules are
private.

- Enums the pipeline grows are `#[non_exhaustive]` — `ImageSkipReason`,
  `Warning`, `GemaError`, `LimitKind`, `Phase`, `ImageAction`. Match them with a
  `_` arm.
- `Profile` and `SignaturePolicy` are deliberately exhaustive: closed product
  concepts, and you want the compiler to tell you when they change.
- Structs are exhaustive because callers build `CompressOptions` and tests build
  report fixtures with struct literals. `#[non_exhaustive]` on a struct forbids
  the literal from another crate *even with* `..Default::default()`, so it is not
  used. Adding a field is a breaking change.

There is no error variant for "this document is signed": `SignaturePolicy::Strict`
does not fail, it returns the document untouched. Observe it through
`Report::is_signed` plus an output identical to the input.

What changed in each version is in the [changelog](../CHANGELOG.md).

## Regression benchmarking

To compare the current working tree with a Git revision over a local corpus
of PDFs. The corpus directory and the results root are arguments, so point
them wherever your files live:

```sh
scripts/compare-revisions.sh HEAD ebook 3 /path/to/corpus /path/to/results
```

Then validate rendered output against the immutable originals:

```sh
scripts/compare-visuals.py /path/to/results/<run-id> \
  --against original

# A strict visual-regression gate between the two compressed revisions:
scripts/compare-visuals.py /path/to/results/<run-id> \
  --against baseline --max-changed-pct 0
```

The default `--pages auto` samples the document uniformly, adds the pages with
the largest raster footprint, and includes signature-widget pages discovered
with qpdf. Reports include pixel-change rate, MAE, RMS, PSNR, heatmaps, and
side-by-side sheets. Explicit page/range selection remains available.

The corpus is read-only. Derived PDFs, timings, validation logs, checksums and
the summary are written to a timestamped directory under the results root you
pass, which is expected to live outside the repository; nothing from the corpus
is copied into this repository. Run `scripts/compare-revisions.sh --help` to override the
baseline, profile, repetitions, corpus or results root.
