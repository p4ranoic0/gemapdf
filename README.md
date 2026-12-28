<a href="https://henrrygarcia.com/herramientas/"><img src="https://raw.githubusercontent.com/p4ranoic0/gemapdf/main/docs/social-preview.jpg" alt="GemaPDF: compress, edit and protect PDFs in the browser or in native Rust" width="100%"></a>

# GemaPDF

[![crates.io](https://img.shields.io/crates/v/gema-compress.svg)](https://crates.io/crates/gema-compress)
[![docs.rs](https://docs.rs/gema-compress/badge.svg)](https://docs.rs/gema-compress)
[![CI](https://github.com/p4ranoic0/gemapdf/actions/workflows/ci.yml/badge.svg)](https://github.com/p4ranoic0/gemapdf/actions/workflows/ci.yml)
[![license](https://img.shields.io/crates/l/gema-compress.svg)](https://github.com/p4ranoic0/gemapdf)
[![MSRV](https://img.shields.io/crates/msrv/gema-compress.svg)](https://github.com/p4ranoic0/gemapdf)

**Compress, edit, redact and encrypt PDFs with pure Rust, in the browser tab or on
your server.** Files never have to leave the device, and there is no AGPL code
anywhere in the tree.

**[Try it live](https://henrrygarcia.com/herramientas/pdf/comprimir/)** (in Spanish, no sign-up: your PDF is processed on your computer) ·
[Reference](docs/REFERENCE.md) · [Changelog](CHANGELOG.md) · [API docs](https://docs.rs/gema-compress)

## What you can do

| | |
|---|---|
| **Compress** | Downsample and re-encode the images in a PDF, JPEG 2000 scans included. If the result would be bigger, you get the original back. |
| **Edit text** | Replace or erase text inside the page content, not with a white box on top. |
| **Edit images** | Move, resize or delete images already on the page, without re-encoding them. |
| **Redact** | Remove text for real from the regions you mark. Pages it cannot clean safely are left untouched and reported. |
| **Arrange pages** | Select, reorder and rotate, keeping bookmarks, links and form fields that still apply. |
| **Password** | Open protected PDFs, or encrypt with AES-256. |

Visible signatures and stamps stay visible after compressing. Compression and each
of those edits returns a report of what changed and what did not.

## Pick your starting point

| I want to… | Use | You need |
|---|---|---|
| Just shrink or edit a PDF | [The free web tools](https://henrrygarcia.com/herramientas/) (in Spanish) | Nothing |
| Add PDF features to a web page | [`gema-wasm`](#in-a-web-page) | A browser |
| Compress files from a terminal or script | [`gema-cli`](#in-the-terminal) | [Rust](https://rustup.rs) to install it |
| Call it from a Rust program | [`gema-compress`, `gema-edit`](#in-rust) | Rust |

## In a web page

### Try it in one minute

Save this as `compress.html` and open it in your browser. There is nothing to
install, and the PDF stays on your computer.

```html
<!DOCTYPE html>
<meta charset="utf-8">
<input type="file" id="pdf" accept="application/pdf">
<p id="status">Choose a PDF</p>

<script type="module">
  import init, { compress_with_report } from "https://cdn.jsdelivr.net/gh/p4ranoic0/gemapdf@wasm-v0.14.14/gema_wasm.js";

  const ready = init(); // downloads the engine once
  const status = document.getElementById("status");

  document.getElementById("pdf").onchange = async (event) => {
    try {
      const file = event.target.files[0];
      status.textContent = "Compressing…";
      await ready;

      const input = new Uint8Array(await file.arrayBuffer());
      const { output } = compress_with_report(input, "ebook", null, null);

      const link = document.createElement("a");
      link.href = URL.createObjectURL(new Blob([output], { type: "application/pdf" }));
      link.download = "compressed.pdf";
      link.textContent = `Download: ${input.length} → ${output.length} bytes`;
      status.replaceChildren(link);
    } catch (error) {
      status.textContent = `Could not compress it: ${error}`;
    }
  };
</script>
```

### In a project with a bundler

```sh
npm install github:p4ranoic0/gemapdf#wasm-v0.14.14
```

Then import from `"gema-wasm"` instead of the URL above. If you only need one
half, `"gema-wasm/compress"` and `"gema-wasm/edit"` are smaller. Calls block the
thread while they run, so use a Web Worker for large files.

### Common tasks

Every call takes the PDF as a `Uint8Array` (`input`). Call `await init()` once
before the first one. **Page numbers start at 0**, and positions are in PDF
points (72 per inch) measured from the **bottom left** corner of the page.

```js
// Make it smaller: "screen" (smallest) | "ebook" (balanced) | "printer" (best quality)
const small = compress(input, "ebook");

// Keep page 3, turned 90° clockwise, then page 1. The rest are dropped.
const pages = arrange_pages(input, [{ source: 2, rotate: "r90" }, { source: 0 }]).output;

// Change a text that is already in the PDF
const area = { id: "date", page: 0, x: 50, y: 700, width: 200, height: 20 };
const changed = replace_text_glyphs(input, [{ region: area, new_text: "2027" }]);
// changed.output is the PDF; changed.report says if it was replaced, or why not

// Remove text for good. Check every page: "needs_raster" means it was NOT redacted.
const redacted = redact_text_regions(input, [area]);
const failed = redacted.pages.filter((page) => page.status !== "redacted");

// Delete the first image in the document
const [image] = list_images(input);
const noImage = edit_images(input, [
  { page: image.page, index: image.index, expected: image.rect, target: null },
]).output;

// Add a password (AES-256), or remove one you know
const locked = encrypt(input, "correct horse");
const unlocked = decrypt(locked, "correct horse");
```

Replacing text reuses the letters the PDF's own font already has, so some
replacements are refused. Always read the report before you save the result. All the
options are in the [reference](docs/REFERENCE.md#webassembly).

## In the terminal

```sh
cargo install gema-cli

gema compress in.pdf out.pdf                       # balanced: 150 dpi
gema compress in.pdf out.pdf --profile screen      # smallest: 72 dpi
gema compress in.pdf out.pdf --signatures strict   # leave signed PDFs untouched
gema analyze in.pdf                                # look before you compress
```

## In Rust

```sh
cargo add gema-compress   # compression
cargo add gema-edit       # text, images, pages, redaction, passwords
```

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

More runnable code: [`compress.rs`](crates/gema-compress/examples/compress.rs)
and [`edit.rs`](crates/gema-edit/examples/edit.rs).

## Why not Ghostscript?

Most PDF compression on the web wraps Ghostscript, on a server or compiled to
WebAssembly. That means an AGPL-3.0 dependency and a large download.

- **WASM bundle size:** 2.14 MB (2,243,921 bytes), or 0.83 MB with `gzip -9`
  (870,614 bytes), for everything above. Published `ghostscript-wasm` builds are
  around 14 MB. Ours is measured on the artifact tagged `wasm-v0.14.14`; theirs
  is the published figure, not our own measurement. MB here means MiB.
- **License:** MIT OR Apache-2.0, with permissive dependencies only, checked by
  `cargo-deny`. You can ship it inside a closed-source product.
- **One codebase:** the same crates compile to WebAssembly and to native code.

Ghostscript is a full PostScript and PDF interpreter; GemaPDF is not, and it does
not render pages.

## Know before you use it

- **How much you save depends on the file.** High-resolution scans shrink a lot,
  text-only PDFs hardly at all. The [public benchmark](docs/BENCHMARK.md) against
  Ghostscript shows where GemaPDF wins and where it loses.
- **Compressing a signed PDF breaks the digital signature** by default, although
  its image stays visible. Use the `strict` signature policy to leave signed
  files byte for byte unchanged.
- **CCITT and JBIG2 images are not recompressed**, nor are JPEG 2000 files outside
  the [supported profile](crates/gema-jpx#profile). They are kept as they are.
- **Erasing text is not redacting.** `remove_text_glyphs` and
  `replace_text_glyphs` report what may survive; use `redact_text_regions` when
  the text must be gone.
- **Building `gema-wasm` from crates.io** for `wasm32-unknown-unknown` needs a
  [rustflag](docs/REFERENCE.md#building-it-yourself). The npm package does not.

## Crates

| Crate | What it is |
|---|---|
| [`gema-compress`](crates/gema-compress) | The compression engine. |
| [`gema-edit`](crates/gema-edit) | Text, images, pages, redaction and passwords. |
| [`gema-jpx`](crates/gema-jpx) | JPEG 2000 decoder for scanned documents: gray, RGB and CMYK, tiles and quality layers. `no_std`, no dependencies. |
| [`gema-cli`](crates/gema-cli) | The `gema` command. |
| [`gema-wasm`](crates/gema-wasm) | JavaScript bindings for all of the above. |

`gema-core` is the old name of `gema-compress` and gets no updates.

## Support and consulting

GemaPDF is free. If it saves you work, you can help keep it going:

- [Ko-fi](https://ko-fi.com/hgarcia): one-time or monthly. Write "GemaPDF" in your message.
- Yape (from Peru): scan this code.

<img src="https://raw.githubusercontent.com/p4ranoic0/gemapdf/main/docs/donate/yape.png" alt="Yape QR code to support GemaPDF" width="300">

**Need help adding it to your product?** I advise on integrating GemaPDF: browser,
server or custom PDF workflows. [Get in touch](https://henrrygarcia.com/#contacto).

## Contributing

Found a PDF that breaks or barely shrinks?
[Open an issue](https://github.com/p4ranoic0/gemapdf/issues) and say what
`gema analyze` prints. Please do not attach private documents.

What is planned is in [`TODO-v2.md`](TODO-v2.md), and the reasoning behind the
design in [`docs/V2-DESIGN.md`](docs/V2-DESIGN.md).

## License

[MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
