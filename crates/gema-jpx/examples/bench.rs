//! `cargo run --release -p gema-jpx --example bench -- <dir> [discard_levels] [repeats]`:
//! decodes every `.jp2` in a directory and prints only totals.
use gema_jpx::{decode, DecodeOptions};
use std::time::Instant;

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = args.next().expect("directorio");
    let discard_levels: u8 = args.next().map(|a| a.parse().unwrap()).unwrap_or(0);
    let repeats: usize = args.next().map(|a| a.parse().unwrap()).unwrap_or(1);
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "jp2"))
        .collect();
    files.sort();
    let inputs: Vec<Vec<u8>> = files.iter().map(|p| std::fs::read(p).unwrap()).collect();
    let opts = DecodeOptions {
        discard_levels,
        ..Default::default()
    };
    let start = Instant::now();
    let mut ok = 0;
    for _ in 0..repeats {
        for bytes in &inputs {
            ok += usize::from(decode(bytes, &opts).is_ok());
        }
    }
    let total = start.elapsed().as_secs_f64();
    println!(
        "{} imágenes × {repeats}: {ok} ok, {:.2} s, {:.0} ms por imagen",
        inputs.len(),
        total,
        total * 1000.0 / (inputs.len() * repeats) as f64
    );
}
