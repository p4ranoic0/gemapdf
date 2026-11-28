//! Compress a PDF with one of the built-in profiles and print a summary.
//!
//! ```sh
//! cargo run --release -p gema-compress --example compress -- in.pdf [screen|ebook|printer] [out.pdf]
//! cargo run -p gema-compress --example compress   # no argument: uses a synthetic PDF
//! ```

use flate2::{write::ZlibEncoder, Compression};
use gema_compress::{compress, CompressOptions, ImageAction, Profile};
use lopdf::{dictionary, Document, Object, Stream};
use std::io::Write;

/// One-page PDF holding a 1200x1200 lossless RGB gradient with a little
/// noise, so there is an image for the pipeline to recompress.
fn synthetic_pdf() -> Vec<u8> {
    const N: usize = 1200;
    let mut rgb = Vec::with_capacity(N * N * 3);
    let mut seed = 0x2545_f491u32;
    for y in 0..N {
        for x in 0..N {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = (seed >> 28) as u8;
            rgb.extend_from_slice(&[
                (x * 255 / N) as u8 ^ noise,
                (y * 255 / N) as u8,
                ((x + y) * 255 / (2 * N)) as u8,
            ]);
        }
    }

    // Scanners usually deliver lossless Flate rasters; so does this PDF.
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
    enc.write_all(&rgb).expect("deflate in memory");
    let rgb = enc.finish().expect("deflate in memory");

    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let image_id = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Image",
            "Width" => N as i64, "Height" => N as i64,
            "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8,
            "Filter" => "FlateDecode",
        },
        rgb,
    ));
    let content_id = doc.add_object(Stream::new(
        dictionary! {},
        b"q 468 0 0 468 72 162 cm /Im0 Do Q".to_vec(),
    ));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        "Contents" => content_id,
        "Resources" => dictionary! { "XObject" => dictionary! { "Im0" => image_id } },
    });
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1
        }),
    );
    let catalog_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog_id);
    let mut out = Vec::new();
    doc.save_to(&mut out).expect("serialize synthetic PDF");
    out
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let input = match args.next() {
        Some(path) => std::fs::read(path)?,
        None => synthetic_pdf(),
    };
    let profile: Profile = args.next().as_deref().unwrap_or("ebook").parse()?;

    let opts = CompressOptions {
        profile,
        ..Default::default()
    };
    let result = compress(&input, &opts)?;
    if let Some(path) = args.next() {
        std::fs::write(path, &result.output)?;
    }

    let report = &result.report;
    let count = |a: ImageAction| report.images.iter().filter(|i| i.action == a).count();
    println!(
        "{} -> {} bytes ({:.1}% of the original)",
        input.len(),
        result.output.len(),
        report.ratio.unwrap_or(1.0) * 100.0
    );
    println!(
        "pages: {}, images: {} (recompressed {}, downsampled {}, kept {}, skipped {}), signed: {}, warnings: {}",
        report.pages,
        report.images.len(),
        count(ImageAction::Recompressed),
        count(ImageAction::Downsampled),
        count(ImageAction::Kept),
        count(ImageAction::Skipped),
        report.is_signed,
        report.warnings.len(),
    );
    Ok(())
}
