# Changelog

All notable changes to GemaPDF are documented in this file. The project follows
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## 0.14.14 — 2026-12-27

### Fixed

- `remove_text_glyphs`, `replace_text_glyphs` and `redact_text_regions` now reach text
  inside Form XObjects, including nested ones. Before, removal skipped it with
  `skipped_unsupported_text` and redaction returned `needs_raster`. The form is
  drawn directly in the page, only on the pages that change. Forms with a
  transparency group, an optional-content layer, their own structure, `Default*`
  color spaces, or unbalanced or unknown operators are left as before.
- When another page still uses the form, its text stays there: removal and
  replacement report the `form_xobject` risk and redaction returns `needs_raster`.

## 0.14.13 — 2026-12-27

### Changed

- Error messages, warnings and the `gema` command's help and output are in English.
  Match on error variants and `warnings[].kind`, not on the text.
- `redact_text_regions` accepts more pages without rasterizing them:
  - Fills and strokes may touch a region when every edge surrounds it, or crosses
    it from side to side and stays visible at least 4 pt beyond both ends, such as
    cell backgrounds and table lines. Edges that end, bend or curve inside, dashes, patterns, and
    shapes that come from a clip still return `needs_raster`.
  - Form XObjects without text are inspected and accepted when all their content,
    including anything clipped by `/BBox`, stays away from the regions.
  - Inline images away from the regions keep their exact data, with a rebuilt
    dictionary. Only uncompressed and Flate images in device color spaces qualify.
  - Images may not cover the 4 pt where a crossing line sticks out.
  - Spaces next to a region are removed with it when `/ToUnicode` maps them to a
    space, instead of rejecting the page.
  - Inline `BDC` properties keep only `MCID`, `Type` and `Subtype`; alternative
    text stored in `/Properties` still returns `needs_raster`.
  - `ExtGState` accepts `AIS`, `TK`, and the names `Identity` and `Default` for
    transfer functions, halftones, black generation and undercolor removal.
- When the document runs out of inspection budget while being sanitized,
  `redact_text_regions` returns `needs_raster` for its pages instead of an error.
- `redact_text_regions` rebuilds the dictionary of each redacted page, its resources
  and its forms from what is needed to paint: known keys, only the resources in use,
  new resource names, standard marked-content tags (others become `Span`) and
  `/ToUnicode` maps written from scratch. What it cannot rebuild returns
  `needs_raster` with the new reason `resource_data`. Page actions, article beads and
  transitions are dropped. Font programs, ICC profiles and image data are not opened.

### Added

- A [public benchmark](docs/BENCHMARK.md) against Ghostscript, with its script.

### Fixed

- `redact_text_regions` could return `redacted` while a copy of the text stayed in
  the name of an `MP`, `BMC` or `BDC` tag, in unused page resources, in resource
  names, or in unknown keys of the page, font, image and structure dictionaries.
- `redact_text_regions` could return `redacted` while a copy of the text stayed in
  the properties of a `BDC` under a key other than `ActualText`, `Alt` or `E`, such
  as `/Contents` of an artifact.

Redaction covers the page only. Text repeated elsewhere in the document (annotations
outside the region, named destinations, page labels, JavaScript, structure IDs) stays,
as in earlier versions.

## 0.14.12 — 2026-12-26

### Fixed

- The `gema-wasm` npm package includes the `LICENSE-APACHE` and `LICENSE-MIT` files
  it declares, and a `THIRD_PARTY_NOTICES.md` with the license text of every library
  compiled into the WebAssembly files (#1).
- The `gema-jpx` crate includes its license files.

No code changes.

## 0.14.11 — 2026-12-26

### Added

- `gema_edit::encrypt` (and `encrypt` in `gema-wasm`) protects a PDF with a
  password: AES-256, revision 6, no usage restrictions, and a random owner
  password that is discarded. Passwords that PDF readers interpret differently are
  rejected with `EditError::InvalidPassword`. Digital signatures stop validating;
  their visible image stays.

### Fixed

- Streams with a wrong `/Length` no longer lose their content: compressing or
  rearranging such a PDF could leave a page blank or drop a visible signature.
  A stream whose end cannot be found is now an error.
- `decrypt` opens AES-256 documents when the password has decomposed accents
  (NFD).

## 0.14.10 — 2026-12-23

### Added

- `gema_edit::decrypt` (and `decrypt` in `gema-wasm`) opens a password-protected
  PDF with its password and returns it without encryption: RC4, AES-128 and
  AES-256. `EditError::WrongPassword` tells a wrong password apart, and
  `EditError::UnsupportedPassword` one that is right but cannot be used: with RC4
  and AES-128, the owner password or a password with non-ASCII letters.

### Fixed

- Images with an inline `/Indexed` palette kept it encrypted, and so came out
  with wrong colors, in PDFs that open without a password but restrict editing.

## 0.14.9 — 2026-12-23

### Fixed

- Compression no longer changes how these images look; when the pixels cannot be
  carried over faithfully the image is kept as it was:
  - CMYK or Indexed images with a non-default `/Decode` came out inverted or
    with wrong colors, and a leftover `/Decode` could outlive the conversion.
  - JPEGs in Separation, DeviceN, Lab or Indexed spaces were rewritten as plain
    gray or RGB.
  - Images with a color-key `/Mask` lost their transparency.
- An image drawn at several sizes is downsampled for its largest use, including
  uses inside Form XObjects, instead of its smallest one. Such documents may be
  larger than before.
- Vector QR codes, single-color drawings and heat maps made of rectangles are no
  longer mistaken for shredded scans. Rasters rebuilt below 100 dpi stay
  lossless.
- Font subsetting and text geometry honor fonts selected through an ExtGState
  `/Font`. Subsetting could drop glyphs that were still shown; `gema-edit` now
  reports such text as unsupported instead of measuring it with the previous font.
- `remove_metadata: false` really keeps `/Info` and the catalog XMP. `/PieceInfo`
  is still always removed.
- When the original document is returned because compression did not help, the
  report no longer says that it was modified or that its images were recompressed.
- Text replacement could reuse character codes from a different font when one call
  carried several replacements.
- JPEG 2000: `max_image_bytes` applies to the reduced image that is decoded, and
  codestreams that declare huge numbers of coding passes without data are rejected.
- Image deduplication bounds the work spent comparing shared dictionaries.
- `gema compress` and `gema remove-text` replace an existing output atomically,
  keeping its permissions and symbolic links.

### Added

- `Warning::EncryptionRemoved` (`encryption_removed`): the input was encrypted
  with an empty user password and the output is not. The CLI prints it.
- `Warning::OriginalKept` (`original_kept`) replaces the untyped `other` warning
  with the same text.

## 0.14.8 — 2026-12-22

### Fixed

- Regional redaction now rejects surviving glyph ink touching a selection,
  including character/word spacing, transformed text and unsupported negative
  or zero text scales. Stroked text conservatively requires rasterization.
  Consecutive removed advances are coalesced across strings and adjacent Tj/TJ;
  unused terminal advances disappear. State changes that prevent safe merging
  require rasterization. Aggregate widths and surviving positions
  remain observable, as documented on the redaction API.
- Redaction, text removal and replacement prune unreachable PDF objects before
  saving modified documents. Overlapping removal regions each count their hits.
- Successful regional redaction sanitizes document Info and catalog XMP, removes
  Metadata/PieceInfo/Thumb from accepted pages, and strips ActualText/Alt/E/T
  from their associated or ambiguous structure elements while retaining the tree.
  No accepted page means byte-identical output. BDC alternative text, attachments,
  AF, outlines, nonempty form values/XFA, and illegible/cyclic data still require
  rasterization. UTF-8 and UTF-16BE tests scan every output object and stream.
- Glyph ink envelopes include at least 0.75 em ascent and -0.2 em descent, even
  with zero or inverted descriptor metrics. Proven blank spaces are distinguished
  from code 32 remapped to a painted glyph. A deterministic independent oracle
  covers 2,000 cases of spacing, scaling, rise, rotated matrices and TJ kerning.
- Signature flattening copies inherited resources, allocates unused XObject
  names and selects the active appearance. Visible signature widgets flatten
  when signed or when their active appearance paints an image, inline image,
  vector path, shading or nonempty text, including nested Forms. Undecodable or
  over-budget appearances flatten conservatively. Only unsigned blank/absent
  appearances stay pending, retaining AcroForm settings and remaining fields.
  Regression coverage includes signing, compressing, signing again and compressing
  without replacing the first visible signature image.

## 0.14.7 — 2026-12-20

### Added

- `gema-edit`: `redact_text_regions` and `redact_text_regions_with` remove glyphs
  and cover regions with black only when the entire requested page passes text,
  painting and residual-content checks. Ambiguous pages return `needs_raster`
  with stable reason codes and retain their original streams and resources.
- Regional redaction accepts a strict ExtGState allowlist, resolves ICCBased
  and Indexed colour spaces within object budgets, and bounds path patterns by
  their painted paths. Stroke bounds include half line width, caps and miter
  joins. Unknown graphics keys, unsafe text colours and direct shading still
  require rasterization. Paragraph-line corpus checks cover Chrome Arial,
  Quartz and ReportLab without rasterizing supported pages.
- `gema-wasm` (`edit`): plain JS redaction contract with `Uint8Array` output and
  per-page decisions. Metadata and XMP remain outside regional inspection.

## 0.14.6 — 2026-12-20

### Added

- `gema-wasm`: optional `compress` and `edit` features, both enabled by default.
  Separate web artifacts expose compression as `gema-wasm/compress` and editing
  as `gema-wasm/edit`; the root import retains the complete API and size.
  Builds without either feature fail with an explicit diagnostic.
- WASM size gate builds all three artifacts. npm release packaging includes both
  subdirectories, typed subpath exports and asset paths; resume checks the
  transformed manifest and all partial artifacts. A local package smoke test
  verifies tarball contents, installation, imports and WASM initialization.

## 0.14.5 — 2026-12-20

### Fixed

- `gema-edit`: list and edit images fully contained in shared rectangular
  page clips, including Chrome/Skia PDFs. Moving and resizing preserve image
  orientation, outer transforms and marked-content sequences crossing `q`/`Q`.
  Destinations must remain inside the shared clip; genuinely cropped shared
  images and non-rectangular shared clips remain unsupported.

## 0.14.4 — 2026-12-20

### Fixed

- `gema-compress`: recompress four-component CMYK JPEG 2000 images, including
  `DeviceCMYK` and `ICCBased` with `/N 4`, using the existing CMYK-to-RGB
  conversion and writing the matching RGB color space for the output JPEG.
  Images with `/Decode` overrides remain unchanged.
- `gema-jpx`: accumulate code-block contributions across quality layers and
  decode LRCP, RLCP, RPCL, PCRL and CPRL within the single-precinct profile.
  Apply inverse ICT to only the first three components when MCT is enabled,
  preserving additional channels such as CMYK black. Quality layers are bounded
  by `Limits::max_layers` (256 by default); progression changes remain unsupported.
- `gema-jpx`: accept enumerated CMYK in JP2 colour boxes and advisory unknown-colour
  and precedence fields when there is a single colour specification.
- `gema-jpx`: decode tile grids and assemble ordered tile-parts, including a
  final zero `Psot`. Reconstruct each tile with its own coordinates, reduced
  bounds and component transform. Support 32/64 code-block dimensions and
  reversible 5/3 with RCT, alongside 9/7 with ICT. Pixel limits cover the whole
  image; `Limits::max_tiles` defaults to 65,535. Degenerate reconstruction from
  an empty lowest resolution and unaligned PCRL/CPRL remain unsupported.

## 0.14.3 — 2026-12-20

### Fixed

- `gema-compress`: always remove application-private `/PieceInfo` data from
  the catalog, pages, page-tree nodes and stream dictionaries. Embedded
  Illustrator source data left unreferenced is removed by the existing
  cleanup, reducing file size without changing page content, even when
  metadata removal is disabled.

## 0.14.2 — 2026-12-16

### Fixed

- `gema-edit`: images cropped by explicit clipping paths now report the
  intersection of the image and clip bounding boxes. Moving or resizing a
  cropped image transforms its outermost exclusive `q … Q` group, keeping the
  clip and image together, including under non-identity CTMs. Selection checks
  use the visible box; deletion still removes only the image invocation and
  its unused object.
- Images with empty visible boxes or clips shared with text or other painting
  operations are omitted from `list_images`, preserving original invocation
  indices. Editing them reports `skipped_clipped`. Clip bounds approximate
  non-rectangular paths; clips without an exclusive enclosing graphics-state
  group cannot be moved independently. Images without clips behave as before.

## 0.14.1 — 2026-12-16

### Fixed

- `gema-edit`: read ASCII85 and ASCIIHex content streams, including their short
  aliases and chains followed by Flate without a predictor, with bounded
  decoding at every stage. Text removal, replacement and image editing now
  work on these pages, including PDFs produced by ReportLab. Rewritten streams
  use Flate alone or no filter.
- `list_images` skips whole pages with unreadable or ambiguous content and
  continues listing other pages with their original page numbers. The return
  type has no field for skipped-page warnings; budget limits still return an
  error. `edit_images` reports `skipped_content` only for edits on those pages.

## 0.14.0 — 2026-12-16

### Added

- `gema-edit`: `list_images` and `edit_images` list, move, resize and delete
  existing image invocations on a page, inline images included, without
  re-encoding their bytes. Moving or resizing wraps the invocation in
  `q M cm … Q`, so other operators stay byte for byte; rotated or skewed CTMs
  are supported. Indices are the original per-page ordinals; boxes use PDF
  user space (no `/Rotate`, no MediaBox shift), like `TextRegion`.
- Deleting removes the invocation and, when nothing else draws the image,
  its resource entry and the image object itself. The report says so in
  `bytes_removed` and carries the signature indicators; if another page, Form
  or reference still uses the image, or its use cannot be checked, the bytes
  stay and the flag is false.
- Stale selections, singular matrices and invalid target boxes are skipped
  with their own status instead of failing the document.
- `gema-wasm`: `list_images` and `edit_images` bindings.
- New fuzz target `edit_images`, part of the daily CI run.

### Limits

- Images drawn inside Form XObjects are not listed in this version.

## 0.13.0 — 2026-12-03

### Added

- Banded-scan reconstruction. Some PDF printers (seen with PDF24 Creator plus
  Ghostscript) break each scanned page into hundreds of thousands of filled
  rectangles, one per run of equal pixels, or into image strips one or two
  pixels tall, inline or as XObjects. Neither can be downsampled, so such files
  barely shrank. A new pass detects runs of at least 256 such paints on an
  integer grid, repaints them into one bitmap at their native resolution (with
  a soft mask where nothing was painted), replaces the run with a single image
  in the same place, and lets the usual pipeline transcode it to JPEG.
- Conservative by construction: other operators split a run instead of being
  absorbed; colors outside DeviceRGB/DeviceGray, unresolvable graphics states
  and malformed content leave the stream untouched; with inherited
  transparency a run is rebuilt only if no pixel is painted twice. Strip
  images left unused are removed from the form and page resources.
- No API changes.

### Validation

- On the private document that motivated it (100 pages, 90.8 MB), output goes
  from 86.4 MB to 13.2 MB with the `ebook` profile and 10.5 MB with `screen`,
  and passes the internal legibility gate. The other 24 documents of the
  private corpus come out byte-for-byte the same size as with 0.12.2.
- A new fuzz target, `raster_rebuild`, runs in the daily CI job.
- The WASM artifact grows 87,140 bytes (34,129 with `gzip -9`).

## 0.12.2 — 2026-11-28

### Changed

- Every non-image `FlateDecode` stream is re-deflated at the maximum level when
  that makes it smaller, not only streams over 50 KiB; streams with
  `/DecodeParms` are included, since only the Flate layer changes.
- Content streams of pages and form XObjects are rewritten with each number in
  its shortest form (`-68.000000` → `-68`, `0.5` → `.5`) without changing any
  value. Strings, hex strings, dictionaries, names, comments and inline image
  data pass through byte for byte, and any stream that cannot be tokenized
  unambiguously is left as it was.
- No API changes.

### Validation

- On a private corpus, output shrinks by 2.9 MB (24 documents) from the
  re-deflating and by a further 5.2 MB (13 documents, −2.2 %) from the number
  normalization. Rendered pages are identical (1,043 pages at 100 dpi in
  grayscale, plus 270 pages at 72 dpi) and extracted text is identical.
- A new fuzz target, `content_normalize`, runs in the daily CI job.
- The WASM artifact grows 6,112 bytes (1,794 with `gzip -9`).

## 0.12.1 — 2026-11-28

### Changed

- Dependencies: `lopdf` is now used without its default features, so `chrono`,
  `jiff` and `time` leave the dependency tree (`Cargo.lock` goes from 186 to
  158 packages) and `rayon` is only pulled in on native targets. The
  RUSTSEC-2026-0543 exception in `cargo-deny` is removed because it no longer
  applies.
- The WASM artifact is smaller: 1,676,042 bytes raw (658,185 with `gzip -9`),
  23,844 bytes less than 0.12.0.
- No API changes. Compression output is byte-identical to 0.12.0 on the private
  corpus (25 documents).

### Validation

- CI now builds the documentation, checks semver compatibility and compares
  `gema-jpx` against the OpenJPEG oracle.

## 0.12.0 — 2026-11-28

### Added

- `gema-jpx`, a new crate: GemaPDF's own JPEG 2000 decoder, with no
  dependencies, `no_std` and no unsafe code. It decodes the profile that
  scanners write into PDFs (JP2 or raw codestream; one or three 8-bit
  components; one tile and one layer; LRCP; 64×64 code-blocks; 9/7 wavelet;
  ICT) and can decode at a reduced resolution. Anything else returns
  `Unsupported` with the feature that is missing.

### Changed

- `gema-compress` recompresses `/JPXDecode` images in that profile like any
  other scan: downsampling to the effective DPI and JPEG output. When
  downsampling allows it, the image is decoded directly at a reduced
  resolution. Images outside the profile, and images whose PDF dictionary
  changes the codestream (`/Decode`, `/SMaskInData`, a color space other than
  RGB, gray or ICC with 1 or 3 components, or dimensions that do not match), are
  still kept untouched with `ImageSkipReason::Jpx`.

### Validation

- `gema-jpx` matches OpenJPEG 2.5.4 within 1 per channel on every fixture and on
  65 JPX images from real scanned documents. Decoding at a reduced resolution
  gives the same compressed output as decoding in full and then downsampling,
  about three times faster.
- On a private 39 MB document whose weight was 25 MB of JPX scans, the `ebook`
  level of the web tool goes from about 28 MB to 9.5 MB, with the scanned text
  still legible.
- The wasm artifact grows 35,985 bytes (15,785 with `gzip -9`).

## 0.11.0 — 2026-11-27

### Changed

- `remove_text_glyphs` now erases on pages whose `/Rotate` is a multiple of 90.
  A glyph qualifies when it is upright in user space or upright as the page is
  displayed; regions stay in user space. `/UserUnit`, off-origin boxes and other
  rotations are still skipped.
- `cargo deny` ignores RUSTSEC-2026-0543 (chrono unmaintained), which only
  reaches the build through `lopdf` 0.43 and has no upgrade available.

### Validation

- On a private corpus, pages without `/Rotate` give byte-identical output to
  0.10.0 for the same regions. On rotated pages with text, the requested words
  are removed and every other glyph keeps its code and position.
- The wasm artifact grows 88 bytes.

## 0.10.0 — 2026-11-15

### Added

- `gema_edit::arrange_pages` selects, orders and rotates the pages of one
  document by replacing its page tree instead of rebuilding the document, so
  everything hanging from the catalog (outlines, named destinations, links,
  optional content, XMP, Info, AcroForm, structure tree) is kept. Inherited
  `Resources`, `MediaBox`, `CropBox` and `Rotate` are pushed down to each page;
  the requested rotation is added to the page's own.
- When pages are dropped, `ArrangeReport` counts what stops making sense:
  outline items and links left without a destination, named destinations
  removed, form fields left without widgets, and any other reference to a dropped
  page, which is set to null. Page labels are dropped whenever the order or count
  changes, and the structure tree with `MarkInfo` whenever pages are dropped. No
  dropped page stays inside the file.
- Empty plans, out-of-range or repeated pages, and encrypted documents are
  rejected with `EditError::PagePlan` and `EditError::Encrypted`.
- `gema-wasm` exports `arrange_pages(input, plan)` returning `{ output, report }`.
- A daily `arrange_pages` fuzz target.

### Validation

- Against the pdf-lib path the site used, on synthetic documents: identical
  order, rotation and page boxes, pdf.js renders identical to the rotated source
  (0 differing pixels) and a clean `qpdf --check`, while keeping the catalog
  entries pdf-lib dropped. About 2x faster on 72-81 MB scans, but with about 4x
  the additional memory (the input is copied into WASM memory and fully loaded).
- WASM package: 1,664,350 bytes, 655,750 with `gzip -9` (+55 KB raw, +16.8 KB
  gzip over 0.9.0).

0.9.0 was prepared but never tagged or published; 0.10.0 is the first release
that carries it.

## 0.9.0 — 2026-11-12

### Breaking

- `CompressOptions` gains the exhaustive `grayscale` field (default `false`).
  Full struct literals must add it; `..Default::default()` callers are unaffected.

### Added

- Opt-in grayscale conversion of eligible color image XObjects, exposed by
  `--grayscale` in the CLI and `grayscale` in WASM options. Text and vectors keep
  their colors. Conversion uses the RGB decoded by the existing engine and
  rounded luma `0.30 R + 0.59 G + 0.11 B`, at the same dimensions as color output.
- Eligible color images that color would keep unchanged remain byte-identical
  in grayscale mode and are reported as `kept_original`. Signature/seal images, unsupported images,
  non-identity Decode, color-key masks and soft-mask groups are also residuals;
  inline images are reported by page. Already-gray images keep their existing path.
- `Warning::Grayscale` and the optional JSON `grayscale` payload report converted
  images, oversize versus the color candidate, residual reasons and all pages that
  reach residual images. F10 and strict-signature returns report `applied: false`
  with zero counters. Reports without the option retain their existing JSON shape.

### Validation

- On 25 scanned documents (2,857 pages), grayscale saves 5.229% against color at
  identical settings and dimensions; the 12 additional documents save 5.313%.
  All six predeclared quality/OCR criteria pass, using an OCR noise floor frozen
  before grayscale compression. CPU is 1.634 times color and remains a trade-off
  for the caller. This is a local release preparation; WASM package size is not
  claimed until its separate gate can run with the required local tools.

## 0.8.2 — 2026-10-06

### Fixed

- `dedupe_images` compares image dictionaries by resolved value instead of literally:
  the optional `/Type` is ignored and references are resolved, so `/ColorSpace` written
  as a name or as a reference to the same name, or as distinct ICC objects with equal
  bytes, no longer keeps byte-identical images apart. Images with `/SMask`, preserved
  images and soft masks are still excluded. Measured on the corpus document with repeated
  images: 20.65 → 14.39 MB (ebook), renders and extracted text identical.

### Size

- WASM 1,574,732 bytes raw and 625,719 with `gzip -9`.

## 0.8.1 — 2026-10-06

### Fixed

- Font subsetting no longer abstains on a `CIDFontType2` without `CIDToGIDMap`: the
  missing entry means `Identity` (ISO 32000-1, 9.7.4.2).
- A `/DA` default appearance now protects only the font resource it names (the last
  `Tf` operand); an unreadable `/DA` keeps the previous document-wide abstention, and
  `/AcroForm/DR` fonts stay untouched. Measured on the two corpus documents with forms
  that abstained: −0.78 MB and −1.03 MB, with identical renders and extracted text.

### Size

- WASM 1,567,790 bytes raw (+5,257) and 623,341 with `gzip -9` (+1,883).

## 0.8.0 — 2026-10-04

### Breaking

- `CompressOptions` gains the exhaustive `subset_fonts` field (default `false`).
  Code that builds `CompressOptions` with a full struct literal must add it; code
  that uses `..Default::default()` is unaffected. The CLI (`--subset-fonts`) and
  WASM (`subset_fonts`) option are opt-in.

### Added

- Opt-in subsetting of embedded TrueType fonts in `CIDFontType2`: glyph IDs are kept,
  unused outlines are emptied, and only the tables a PDF renderer uses are kept
  (`head hhea maxp loca glyf hmtx cvt fpgm prep OS/2 cmap post` v3). Fonts reachable
  from `/AcroForm/DR`, `/DA` or unresolved resources are left untouched. Measured on the
  largest affected document of the corpus: 42.37 → 37.01 MB, with identical renders on
  727 pages (poppler, max pixel delta 0) and identical extracted text.

### Security

- `crossbeam-epoch` 0.9.18 → 0.9.21 (RUSTSEC-2026-0204), reached transitively through `rayon`
  from `gema-compress`, so it was in the published tree, not only in dev. Lockfile-only change.
  Measured cost in the `.wasm`: +50 bytes raw, +59 gzip (A/B against the unchanged lockfile,
  which rebuilds the published 0.7.0 artifact byte for byte at 1 488 322).

### Tooling

- `cargo deny` now checks `advisories`, in CI and in the pre-commit hook. It never did: both ran
  `check bans licenses sources`, and `deny.toml` had no `[advisories]` section, which is how the
  advisory above went unnoticed. RUSTSEC-2026-0192 (`ttf-parser` unmaintained, pinned by
  `lopdf` 0.43, no safe upgrade) is ignored by id in `deny.toml`, with the reason and the
  condition that lifts it.
- New fuzz target `edit_text`, covering `remove_text_glyphs_with` and `replace_text_glyphs`.
  `gema-edit` had no fuzz target at all, and its replacement path is the newest parser code.
- Fuzzing runs daily in CI (all four targets, 120 s each, corpus seeded from the repo fixture and
  kept across runs); crashes are uploaded as artifacts. It does not run on push.
- CI caches Cargo builds and installs `wasm-pack` 0.15.0 from the official binary instead of
  compiling it on every run (77 s measured in run 35536266044).

## 0.7.0 — 2026-09-20

### Added

- `replace_text_glyphs` in `gema-edit`: replaces text **inside the content stream** by reusing
  codes that the same font already draws, preserving the original typography. New types:
  `TextReplacement`, `ReplacementResult`, `ReplacementReport`, `ReplacementStatus`, and
  `REPLACEMENT_REPORT_SCHEMA_VERSION` (a dedicated schema, v1, independent of the removal
  report).
- New `EditOptions` fields: `max_scan_pages` (default 8) and `max_width_delta_em` (default 0.10).
- New `replace_text_glyphs` export in `gema-wasm`, with the same shape as `remove_text_glyphs`.

### Limitations

- Only reuses codes that the font **already draws** in a visible run of the document. It does not
  read the font program, so it cannot discover new glyphs: when it cannot prove that a glyph
  exists, it rejects with `skipped_no_reusable_code`, which **does not** claim that the glyph is
  missing.
- Measured on the real corpus of scanned case files: 0 of 971 embedded fonts can write a complete
  Spanish alphabet, because 80.9% are subsets. Per real editing operation the picture is
  different: 16 of 23 regions in one case file and 15 of 22 in another end in `replaced`. Free-form
  text replacement is out of scope.
- One line per replacement. Rejects content marked with `/ActualText` or `/Alt`, text inside Form
  XObjects, and selections that mix lines or fonts.
- A narrower replacement leaves a gap: `TJ` compensation preserves the position of subsequent
  text, and the text is not compressed with internal adjustments.

### Unchanged

- `remove_text_glyphs`, its v1 report schema, and its statuses are unchanged.

### Measured

- The `.wasm` ceiling rises from 1,430,909 to 1,492,639 bytes, measured and ratified in
  `scripts/wasm-size-gate.sh`.

### Fixed

- README: the WASM bundle size quoted 1,519,364 bytes, which was an
  intermediate build without LTO. The `gema_wasm_bg.wasm` published as
  `wasm-v0.6.0` measures 1,430,909 bytes (569,305 with `gzip -9`).

### Medido y descartado

- **Exporting `max_pages` / `max_objects` / `max_total_work_bytes` /
  `max_stream_bytes` and cancellation through `gema-wasm`.** Cancellation in the
  browser already works by terminating the worker (a synchronous `.wasm` call
  cannot poll a flag without `SharedArrayBuffer`). For the limits, four
  synthetic adversarial PDFs were run through the deployed site build: 20,000
  pages (OK, 1.5 s), 500,000 objects (OK, 144 s), a 205 KB file whose content
  stream inflates to 200 MB (OK, 1.0 s) and 300 flat 4000×4000 images, about
  14 GB decoded (OK, 115 s, renderer under 1 GB thanks to the 256 MiB batches).
  None crashed or hung, and the real corpus already reaches 375 pages and
  31,483 objects, so a tight limit would reject real documents. No 0.7.0.

## 0.6.0 — 2026-09-17

### Changed (breaking)

- `gema-compress` is the compression engine formerly named `gema-core`; the
  `gema-core` 0.5.0 package is the last release under that name. The engine
  remains pure Rust and is shared by native and WebAssembly targets.
- `gema-edit` introduces the public editing API: `TextRegion`,
  `RemovalStatus`, `RemovalResult`, `remove_text_glyphs`, and
  `remove_text_glyphs_with(…, &EditOptions)`. `removed` reports what was
  rewritten; it does not claim that the region is clean.
- `gema-edit`: `EditError` uses English messages and gains
  `LimitExceeded(LimitKind)`. `RemovalResult` exposes `residual_risks`,
  `inspection_incomplete`, `inspection_gaps`, `signature`, `modified`, and
  `not_inspected`, with a versioned JSON report (`schema_version = 1`).
- `gema-wasm`: the editing export is `remove_text_glyphs` and returns the
  report v1; existing consumers must migrate before using this release.
- `gema-cli`: usage errors from `compress` and `analyze` exit with code 1;
  `remove-text` uses 0 for guaranteed output, 1 for an error, 2 for written
  but not guaranteed, and 3 when the report cannot be printed.

### Added

- `gema-edit`: bounded stream reading and conservative residual-risk
  inspection. `EditOptions` limits input bytes, regions, decompressed bytes,
  total decompressed bytes, content operations, and object traversal. Flate
  Decode has a bounded raw-deflate fallback; unsupported filters and gaps are
  reported instead of silently treated as safe.
- Text removal preserves the rest of a line with equivalent `TJ` displacement,
  never rewrites glyphs outside a requested region, and restores the original
  page if re-interpretation finds an unrelated glyph move or code change.
  Shared streams, Form XObjects, annotations, optional content, `ActualText`,
  and signature indicators are reported. Document metadata, XMP and the other
  surfaces listed in `not_inspected` are never inspected, so an empty
  `residual_risks` does not mean the document is clean; this is not a
  redaction primitive.
- `gema-cli`: `remove-text <in> <out> --region [<id>@]<page>:<x>,<y>,<w>,<h>
  [--json]`.
- The compression and editing engines are separate crates; the WebAssembly
  size gate and crate-boundary gate are part of CI.

### Measured

- WASM release package (`wasm-pack build --target web`): **1,413,929 → 1,430,909
  bytes (+17 KB)** against 0.5.0. Link-time optimization, never configured
  before, removes about 151 KB; text editing and residual-risk inspection add
  the rest (per-commit breakdown in `scripts/wasm-size-gate.sh`). A first
  version of the editor that decoded fonts through lopdf's
  `get_font_encoding` pulled in its glyph-name `match` (thousands of arms):
  +889 KB, and the debug module was rejected by V8 with "too many locals".
  Own static tables replace it.

### Verified

- Compression output is byte-identical to `d9d2c77` (before the editing work)
  on the real corpus: 0 bytes of difference, 12/12 identical outputs.
- The bounded stream reader matches lopdf on every page of that corpus: 2,139
  identical pages, 0 different, 0 errors.
- The editing work adds 46,539 raw bytes (+3.4 %) and 18,134 gzip-9 bytes to
  the `.wasm` against `d9d2c77`; the ceiling of 1,430,909 bytes was measured
  and ratified.

## 0.5.0 — 2026-08-29

### Added

- Optional whole-document limits for page count, object count, and estimated
  total image work, with typed `GemaError::LimitExceeded` failures and
  `LimitKind` identifiers. A rejected document never returns partial output.
- `compress_with_control` and the `CancelSignal` trait for cooperative
  cancellation between phases and image batches. Cancellation returns the typed
  `GemaError::Cancelled` error.
- Adversarial coverage for huge page trees, deeply nested objects, absurd image
  dimensions, and oversized inflated streams, plus a fuzz target combining all
  limits with pseudo-random cancellation.
- Structural telemetry behind the non-default `telemetry` cargo feature: counts
  inline images, images reachable only inside Form XObjects, ExtGState
  luminosity soft masks, and uninspectable resources. Consumed by the internal
  `usage_report` example.

  It is **not** stable surface: it lives outside `Report` and the JSON schema,
  is absent from the default build, and changes no output byte. A metric is
  promoted to the contract only if it is shown to drive a decision.

### Changed

- **Incompatible Rust API change:** exhaustive `CompressOptions` gains
  `max_pages`, `max_objects`, `max_stream_bytes`, and `max_total_work_bytes`.
  This requires the semver-0.x bump from 0.4.0 to 0.5.0.
- The existing 256 MiB stream-inflation defense is configurable through
  `max_stream_bytes`. Streams that exceed it remain intact and produce one
  summary warning; `None` preserves the prior 256 MiB default.
- With all new limits unset and no cancellation, output remains byte-identical
  on the 13-document regression corpus. Median measured overhead versus
  `b8a818f` was **+0.34%** across eight counterbalanced rounds (acceptance
  threshold: at most 2%).
- The lockfile updates `chacha20` from 0.10.1, which was yanked, to 0.10.2 via
  `lopdf 0.43` and `rand 0.10.2`. No manifest changed.

### Measured and rejected

- Slice D did not open Slice E. Form XObjects passed the written gate, but the
  previously completed production A/B measured **0 bytes of benefit**. Inline
  images represented **0.062%** of the corpus input. Of eight ExtGState
  luminosity soft masks, seven remained byte-identical and the only recompressed
  case showed no visual loss in the measured render (maximum delta: 1/255).

## 0.4.0 — 2026-08-29

### Added

- Esquema JSON versionado del reporte (`report_schema_version`), disponible en
  la CLI mediante `--json` y `--json-images`.
- `document.flattened_signatures` en el esquema JSON: firmas o sellos aplanados
  al contenido de página. Aditivo — `report_schema_version` sigue en 1.

### Removed

- `GemaError::SignedDocument`, que la librería nunca construía. La política
  `Strict` no falla: devuelve el documento intacto, y eso se observa con
  `Report::is_signed` más una salida idéntica a la entrada. Publicar un error
  imposible obligaría a los consumidores a manejarlo para siempre.

### Changed

- **Incompatible para consumidores del binding WASM:** el reporte pasa al
  esquema versionado compartido con la CLI y desaparece `JsReport`. Los campos
  planos se mueven así: `is_signed` → `document.is_signed`,
  `images_preserved` → `images.by_action.preserved` y `flattened_signatures` →
  `document.flattened_signatures`; los contadores por acción pasan a
  `images.by_action.*`, y `warnings` deja de ser un array de strings para pasar
  a objetos `{ kind, object_id?, message }`. `portfolio` necesita actualizar
  `src/components/pdf-tools/compressJob.js` y `src/pages/pdf/Aplanar.jsx` antes
  de tomar esta versión.
- `Profile` y `SignaturePolicy` implementan `Display` y `FromStr`. La CLI y el
  binding WASM delegan en core en vez de repetir el mapeo de nombres; `custom`
  pasa a ser un perfil seleccionable por nombre en ambos.
- Los enums públicos que el pipeline hace crecer — `ImageSkipReason`,
  `Warning`, `GemaError`, `Phase`, `ImageAction` — son `#[non_exhaustive]`:
  agregar variantes deja de ser un cambio incompatible. `Profile`,
  `SignaturePolicy` y las structs de opciones/reporte siguen siendo
  exhaustivas a propósito.
- Toda la superficie pública de `gema-core` está documentada y el crate
  activa `#![warn(missing_docs)]`, que el clippy de CI convierte en error.
- Los tests de `pipeline.rs` se reorganizaron por dominio bajo `pipeline/tests/`
  (`compression`, `masks`, `memory`, `progress`, `signatures` y los `fixtures`
  compartidos). Refactor mecánico: el código productivo quedó byte-idéntico —
  el diff de `pipeline.rs` es una sola línea — y la salida sobre el corpus sigue
  byte-idéntica 11/11.

### Medido y descartado

- **Form XObject recursion for effective DPI.** It was fully implemented and
  measured on the real corpus: **0 bytes of difference and 11/11 byte-identical
  outputs** across 537 MB of input, with no validation failures. Production code
  was reverted because that A/B measured zero compression benefit, leaving the
  conclusion and a characterization test for the gap. The default behavior did
  not change. Slice D later established that Forms do pass the written gate, so
  this was not an acceptance-threshold failure.

- `SignaturePolicy::Flatten` is the documented product default in core, CLI and
  WASM, preserving visible signatures and seals in the compressed document.
- The CLI exposes `--signatures strict|ignore|flatten` and reports the effect on
  signed documents accurately.
- The supported public surface of `gema-core` is limited to its re-exported API;
  implementation modules are private.
- Rust 1.97.1 and wasm-pack 0.15.0 are pinned for reproducible builds.
- Internal diagnostic examples are excluded from the published core package.

### Added

- End-to-end CLI tests and Node-based WASM tests.
- Memory-aware image batches with optional total-work, parallel-image and
  per-image limits. Core/CLI remain opt-in; WASM defaults to a 256 MiB
  scheduling budget.
- Automated original-vs-output and baseline-vs-output rendering checks with
  uniform, raster-heavy and signature-page selection, PSNR/pixel metrics,
  heatmaps and side-by-side review sheets.
- Conservative opt-in image-XObject deduplication in core, CLI and WASM, with
  signature/transparency exclusions and marginal removed-object/byte reporting.
- Conservative scanned-page detection in core, CLI and WASM, sharing the
  effective-DPI content-stream traversal during compression.
- Typed image-skip telemetry with per-document image/byte aggregates in core,
  CLI, WASM and the corpus usage harness.
- Automated license, dependency-source and wildcard checks through
  `cargo-deny`.
- Package validation in CI.
- Initial fuzz targets for `analyze` and `compress`.

### Fixed

- `/SMask /None`, split page-content arrays, adversarial image heights, mask
  warning distinctions and perceptual Q_MAX warning coupling.

- `gema-cli` and `gema-wasm` now specify a version for their local
  `gema-core` dependency, allowing Cargo to prepare them for publication once
  that core version exists in the registry.
- README and roadmap statements now match the implemented signature,
  perceptual-quality and Rayon behavior.
