# GemaPDF

[![crates.io](https://img.shields.io/crates/v/gema-compress.svg)](https://crates.io/crates/gema-compress)
[![docs.rs](https://docs.rs/gema-compress/badge.svg)](https://docs.rs/gema-compress)
[![CI](https://github.com/p4ranoic0/gemapdf/actions/workflows/ci.yml/badge.svg)](https://github.com/p4ranoic0/gemapdf/actions/workflows/ci.yml)
[![license](https://img.shields.io/crates/l/gema-compress.svg)](https://github.com/p4ranoic0/gemapdf)
[![MSRV](https://img.shields.io/crates/msrv/gema-compress.svg)](https://github.com/p4ranoic0/gemapdf)

A pure-Rust, portable PDF compression engine. It ships as five crates:

- **`gema-compress`** — the compression engine itself. Pure Rust, no C bindings,
  no system dependencies. Compiles to both WebAssembly and native code from
  the same source.
- **`gema-edit`** — regional text editing: removes glyphs from requested regions,
  replaces text inside content streams, and reports what may survive; it is not a
  redaction primitive. It also selects, orders and rotates pages in place
  (`arrange_pages`), keeping the document catalog.
- **`gema-jpx`** — a dependency-free JPEG 2000 decoder scoped to the profile
  scanners write into PDFs, so `/JPXDecode` scans are recompressed like any
  other scan instead of being kept as they are.
- **`gema-cli`** — a command-line tool (`gema`) built on `gema-compress` and
  `gema-edit`.
- **`gema-wasm`** — WebAssembly bindings (via `wasm-bindgen`) so the same
  engine runs in a browser tab, client-side, with no server round-trip, including
  `replace_text_glyphs` and `arrange_pages`.

Project license: **MIT OR Apache-2.0** (see [`LICENSE-MIT`](LICENSE-MIT) and
[`LICENSE-APACHE`](LICENSE-APACHE)) — **no AGPL, anywhere in the dependency
tree.** That's a deliberate design constraint, not an accident: it's what lets
`gema-compress` run client-side in a browser and be embedded in commercial or
closed-source products without copyleft obligations.

`gema-core` was renamed to `gema-compress` in 0.6.0; `gema-core` 0.5.0 is the
last version published under that name.

## Why this exists

Most PDF compression on the web is a thin wrapper around Ghostscript, either
shelled out to on a server or compiled to WebAssembly. Ghostscript is AGPL-3.0
— any service built on it that's reachable over a network has to offer its
own source under the AGPL too, and its `ghostscript-wasm` builds run **~14 MB**
of compiled Postscript interpreter in the browser.

GemaPDF takes a different approach: implement the actual PDF image-compression
pipeline (parse, decode, downsample, re-encode, rewrite) in pure Rust, with no
GPL/AGPL code anywhere in the tree. The payoff:

- **WASM bundle size:** 1.96 MB pre-gzip (2,057,130 bytes), 0.76 MB with
  `gzip -9` (796,396 bytes), versus ~14 MB for
  `ghostscript-wasm` (measured on the `wasm-pack build --target web` output of
  `crates/gema-wasm` at 0.14.11 — `pkg/gema_wasm_bg.wasm`, the artifact published
  as `wasm-v0.14.11`; MB here
  means MiB; there is no Ghostscript in the dependency graph to
  compare against, so the 14 MB figure is the published size of AGPL
  ghostscript-wasm builds).
- **License-clean:** permissive dependencies only (enforced with `cargo-deny`),
  safe to embed anywhere, including closed-source and commercial products,
  without triggering AGPL network-use clauses.
- **One codebase, two targets:** the same `gema-compress` crate compiles to
  `wasm32-unknown-unknown` for the browser and to native for the CLI/server,
  with no `#[cfg]`-gated fork of the compression logic.

## What it actually does (honest, measured claims)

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
output/input ratio of 64.7%; see [`docs/USAGE-ANALYSIS.md`](docs/USAGE-ANALYSIS.md)
and [`docs/USAGE-ANALYSIS-v2.md`](docs/USAGE-ANALYSIS-v2.md). *Public benchmark
pending:* it will be run on public-domain PDFs so that anyone can reproduce it.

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
[`TODO-v2.md`](TODO-v2.md). Perceptual (JND) quality selection is available as
an experimental, native-only CLI feature via `--quality-target`. The fuller
design rationale
(why DPI and codec choice are the two big levers, and what the v2.1
"high-compression" native-only mode looks like) is in
[`docs/V2-DESIGN.md`](docs/V2-DESIGN.md).

## The five crates

| Crate | What it is | Targets |
|---|---|---|
| [`gema-compress`](crates/gema-compress) | The compression engine: PDF parsing (via `lopdf`), image decode/downsample/recompress pipeline, progress reporting. | `wasm32-unknown-unknown` + native |
| [`gema-edit`](crates/gema-edit) | Removes glyphs, replaces text inside content streams, and reports residual risks and inspection gaps; it is not a redaction primitive. Selects, orders and rotates pages in place. | native + `wasm32-unknown-unknown` |
| [`gema-jpx`](crates/gema-jpx) | JPEG 2000 decoder for the scanner profile (one tile, one layer, LRCP, 9/7, 8-bit gray or RGB), with reduced-resolution decoding. No dependencies, `no_std`. | `wasm32-unknown-unknown` + native |
| [`gema-cli`](crates/gema-cli) | `gema` binary: `compress` and `analyze` a PDF, and `remove-text` from the command line. | native |
| [`gema-wasm`](crates/gema-wasm) | `wasm-bindgen` bindings exposing `compress`, `analyze`, `compress_with_report`, `replace_text_glyphs`, `arrange_pages`, `decrypt`, and `encrypt` to JS. | `wasm32-unknown-unknown` |

## Usage

### Rust (`gema-compress`)

```rust
use gema_compress::{compress, CompressOptions, Profile};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let input = std::fs::read("input.pdf")?;

    let opts = CompressOptions {
        profile: Profile::Ebook, // Screen | Ebook | Printer | Custom
        ..Default::default()
    };

    let result = compress(&input, &opts)?;
    std::fs::write("output.pdf", &result.output)?;

    println!(
        "{} -> {} bytes ({:.1}% of original, {} images touched)",
        input.len(),
        result.output.len(),
        result.report.ratio.unwrap_or(1.0) * 100.0,
        result.report.images.len(),
    );
    Ok(())
}
```

Two runnable examples live in the repository and ship in the published crates:
[`compress.rs`](crates/gema-compress/examples/compress.rs) and
[`edit.rs`](crates/gema-edit/examples/edit.rs). Both build a small synthetic PDF
when run without arguments:

```sh
cargo run -p gema-compress --example compress                 # synthetic PDF
cargo run --release -p gema-compress --example compress -- in.pdf screen out.pdf
cargo run -p gema-edit --example edit                         # arrange_pages demo
```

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

### Rust (`gema-edit`)

```rust
use gema_edit::{arrange_pages, EditOptions, PageSpec, Rotation};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let input = std::fs::read("input.pdf")?;
    // Keep page 3 (rotated 90 degrees clockwise), then page 1; drop the rest.
    let plan = [
        PageSpec { source: 2, rotate: Rotation::R90 },
        PageSpec { source: 0, rotate: Rotation::R0 },
    ];
    let result = arrange_pages(&input, &plan, &EditOptions::default())?;
    std::fs::write("output.pdf", &result.output)?;
    println!("{} pages out, dropped {:?}", result.report.pages_out, result.report.dropped);
    Ok(())
}
```

`remove_text_glyphs` and `replace_text_glyphs` follow the same shape; see
[`edit.rs`](crates/gema-edit/examples/edit.rs) for a runnable version.

### CLI (`gema-cli`)

```sh
cargo install --path crates/gema-cli
# or, from a release build:
gema compress in.pdf out.pdf --profile ebook

# Preserve cryptographic validity by leaving signed PDFs unchanged:
gema compress in.pdf out.pdf --profile ebook --signatures strict

# Bound concurrent image work and reject single images over 256 MiB:
gema compress in.pdf out.pdf --max-memory-mib 512 --max-parallel-images 4 \
  --max-image-mib 256

# Convert eligible color images to gray; text/vectors and residuals keep color:
gema compress in.pdf out.pdf --grayscale --json

# Collapse repeated byte-identical letterheads/stamps when safe:
gema compress in.pdf out.pdf --dedupe-images

# Subset embedded TrueType CID fonts (glyph IDs are kept):
gema compress in.pdf out.pdf --subset-fonts

# Separate DPI/quality for scans that arrive lossless (Flate):
gema compress in.pdf out.pdf --transcode-dpi 110 --transcode-quality 30

gema analyze in.pdf
```

`gema remove-text in.pdf out.pdf --region <page>:<x>,<y>,<w>,<h>` removes glyphs
from selected regions and reports what may survive; it is not a redaction primitive.

Profiles: `screen` | `ebook` | `printer` | `custom` (default `ebook`; `custom`
takes Ebook's base values and expects `--image-dpi` / `--jpeg-quality` on top).
Signature policies: `flatten` (default, preserves the visible appearance) |
`strict` (returns signed PDFs unchanged) | `ignore`. Both sets are parsed by
`gema-compress` itself (`Profile: FromStr`, `SignaturePolicy: FromStr`), so the CLI
and the WASM binding accept exactly the same names.

### Web (`gema-wasm`)

Build the WASM package:

```sh
cd crates/gema-wasm
wasm-pack build --target web
wasm-pack build --target web --out-dir pkg-compress --out-name gema_wasm_compress -- --no-default-features --features compress
wasm-pack build --target web --out-dir pkg-edit --out-name gema_wasm_edit -- --no-default-features --features edit
```

Partial bundles (raw / `gzip -9`): compression **1,527,942 / 606,567 bytes**, editing **1,097,337 / 434,719 bytes**; import with `import init, { compress } from "gema-wasm/compress"` or `import init, { arrange_pages } from "gema-wasm/edit"` (npm package). The default `gema-wasm` import keeps the complete API; crate builds require at least one of the `compress` or `edit` features (both enabled by default).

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

None of this applies if you only want to call it from JavaScript. That path is
the prebuilt package on the `npm` branch
(`github:p4ranoic0/gemapdf#wasm-v0.X.0`), which already carries the compiled
`.wasm` and its JS glue.

Then, in JS (reading the real exported API from
`crates/gema-wasm/src/lib.rs` — `compress_with_report` returns
`{ output: Uint8Array, report }` and takes an optional progress callback):

```js
import init, { compress_with_report } from "./pkg/gema_wasm.js";

await init(); // loads the .wasm module

const input = new Uint8Array(await file.arrayBuffer());

const { output, report } = compress_with_report(
  input,
  "ebook", // "screen" | "ebook" | "printer"
  { image_dpi: 150, jpeg_quality: 65, max_memory_bytes: 268435456,
    dedupe_images: true,
    signatures: "flatten" }, // optional, or null
  ({ phase, done, total }) => {
    // phase: "analyzing" | "optimizing" | "rewriting" | "done"
    // done/total only present during "optimizing"
    console.log(phase, done, total);
  },
);

console.log(report.ratio, report.images_recompressed, report.warnings);
// `output` is a Uint8Array of the compressed PDF — download or upload it directly.
```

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

### JSON report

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

### API stability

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

Version 0.14.0 adds `list_images` and `edit_images` to `gema-edit` (and to
`gema-wasm`): an image already drawn on a page can be moved, resized or
deleted without re-encoding it, and a deleted image's bytes leave the file
when nothing else uses them.

Version 0.13.0 changes no types. Scans that a PDF printer broke into one filled
rectangle per pixel run, or into image strips one or two pixels tall, are put
back together as a single image (pixel for pixel, at their native resolution)
and then compressed like any other scan. Anything ambiguous is left as it was.

Version 0.12.2 changes no types either. Compression output gets smaller: content
streams are re-deflated whenever that helps, and the numbers inside them are
written in their shortest form without changing their value.

Version 0.12.1 changes no types and no behavior: only dependencies and
tooling.

Version 0.12.0 changes no types in the existing crates. `/JPXDecode` images in
the `gema-jpx` profile are now recompressed instead of skipped with
`ImageSkipReason::Jpx`, which remains for the rest. `gema-jpx` is a new crate.

Version 0.11.0 changes no types. `remove_text_glyphs` now also erases on pages
whose `/Rotate` is 90, 180 or 270 (regions are in user space, without applying
`/Rotate`); those pages used to return `skipped_page_geometry`.

Version 0.10.0 adds `gema_edit::arrange_pages` and two `EditError` variants
(`PagePlan`, `Encrypted`); `EditError` is `#[non_exhaustive]`, so this is additive.

Version 0.9.0 adds the exhaustive `CompressOptions.grayscale` field, default
`false`. Full struct literals must include it; callers using
`..Default::default()` need no change.

Version 0.5.0 adds the exhaustive `CompressOptions` fields `max_pages`,
`max_objects`, `max_stream_bytes`, and `max_total_work_bytes`; this is the
release's incompatible Rust API change.

There is no error variant for "this document is signed": `SignaturePolicy::Strict`
does not fail, it returns the document untouched. Observe it through
`Report::is_signed` plus an output identical to the input.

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

## Roadmap

See [`docs/V2-DESIGN.md`](docs/V2-DESIGN.md) for the design rationale (why
DPI and per-content codec choice are the two highest-impact levers, and what
the native-only "high compression" mode looks like), and
[`TODO-v2.md`](TODO-v2.md) for the itemized, kept-honest list of what's
shipped versus what's still open.
