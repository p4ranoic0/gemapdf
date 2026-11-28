//! Reorder, drop and rotate the pages of a PDF with `arrange_pages`.
//!
//! ```sh
//! cargo run -p gema-edit --example edit -- in.pdf [out.pdf]
//! cargo run -p gema-edit --example edit   # no argument: uses a synthetic PDF
//! ```
//!
//! The plan is "last page first, rotated 90 degrees, then the first page";
//! everything in between is dropped. For text removal see `remove_text_glyphs`.

use gema_edit::{arrange_pages, EditOptions, PageSpec, Rotation};
use lopdf::{dictionary, Document, Object, Stream};

/// Three Helvetica pages, each saying which one it is.
fn synthetic_pdf() -> Vec<u8> {
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font = dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" };
    let mut kids: Vec<Object> = Vec::new();
    for n in 1..=3 {
        let ops = format!("BT /F1 24 Tf 72 700 Td (Page {n}) Tj ET");
        let content_id = doc.add_object(Stream::new(dictionary! {}, ops.into_bytes()));
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "Contents" => content_id,
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => font.clone() } },
        });
        kids.push(page_id.into());
    }
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! { "Type" => "Pages", "Count" => 3, "Kids" => kids }),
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
    let pages_in = Document::load_mem(&input)?.get_pages().len() as u32;
    if pages_in < 2 {
        return Err("the example needs a PDF with at least two pages".into());
    }

    // Indices are 0-based positions in the input; `rotate` is added to the
    // page's current rotation.
    let plan = [
        PageSpec {
            source: pages_in - 1,
            rotate: Rotation::R90,
        },
        PageSpec {
            source: 0,
            rotate: Rotation::R0,
        },
    ];
    let result = arrange_pages(&input, &plan, &EditOptions::default())?;
    if let Some(path) = args.next() {
        std::fs::write(path, &result.output)?;
    }

    let report = &result.report;
    println!(
        "{} bytes, {pages_in} pages -> {} bytes, {} pages",
        input.len(),
        result.output.len(),
        report.pages_out
    );
    println!(
        "dropped pages (0-based): {:?}; outline items cleared: {}, links cleared: {}, named destinations removed: {}, form fields removed: {}",
        report.dropped,
        report.outline_items_cleared,
        report.links_cleared,
        report.named_dests_removed,
        report.form_fields_removed,
    );
    Ok(())
}
