//! Un `/Length` erróneo dejaba la página en blanco al guardar.
use gema_edit::{arrange_pages, decrypt, encrypt, EditOptions, PageSpec, Rotation};

const DRAWING: &[u8] = b"0 0 5 5 re f";

fn pdf() -> Vec<u8> {
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut table = String::from("xref\n0 5\n0000000000 65535 f \n");
    for (i, body) in [
        "<</Type/Catalog/Pages 2 0 R>>",
        "<</Type/Pages/Kids[3 0 R]/Count 1>>",
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 9 9]/Contents 4 0 R>>",
        "<</Length 14>>\nstream\n0 0 5 5 re f\nendstream",
    ]
    .iter()
    .enumerate()
    {
        table += &format!("{:010} 00000 n \n", out.len());
        out.extend(format!("{} 0 obj\n{body}\nendobj\n", i + 1).bytes());
    }
    let start = out.len();
    out.extend(
        format!("{table}trailer\n<</Size 5/Root 1 0 R>>\nstartxref\n{start}\n%%EOF").bytes(),
    );
    out
}

fn drawing(bytes: &[u8]) -> Vec<u8> {
    let doc = lopdf::Document::load_mem(bytes).unwrap();
    doc.get_page_content(doc.get_pages()[&1]).unwrap()
}

#[test]
fn every_operation_keeps_the_page() {
    let opts = EditOptions::default();
    let locked = encrypt(&pdf(), "clave", &opts).unwrap();
    let open = decrypt(&locked, "clave", &opts).unwrap();
    assert!(drawing(&open).starts_with(DRAWING));
    let plan = [PageSpec {
        source: 0,
        rotate: Rotation::R90,
    }];
    let turned = arrange_pages(&pdf(), &plan, &opts).unwrap().output;
    assert!(drawing(&turned).starts_with(DRAWING));
}
