//! Private-corpus check, ignored by default. `GEMA_JPX_CORPUS` names a directory of
//! `*.jp2` files, each with an `*.ppm`/`*.pgm` reference decoded by OpenJPEG.
//! Prints only counts, times and differences — never file names or content.
use gema_jpx::{decode, DecodeOptions};
use std::time::Instant;

fn pnm(bytes: &[u8]) -> (u32, u32, Vec<u8>) {
    let mut fields = Vec::new();
    let mut pos = 0;
    while fields.len() < 4 {
        while bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        if bytes[pos] == b'#' {
            while bytes[pos] != b'\n' {
                pos += 1;
            }
            continue;
        }
        let start = pos;
        while !bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        fields.push(String::from_utf8(bytes[start..pos].to_vec()).unwrap());
    }
    (
        fields[1].parse().unwrap(),
        fields[2].parse().unwrap(),
        bytes[pos + 1..].to_vec(),
    )
}

#[test]
#[ignore]
fn corpus_matches_openjpeg() {
    let Some(dir) = std::env::var_os("GEMA_JPX_CORPUS") else {
        return;
    };
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "jp2"))
        .collect();
    files.sort();
    let (mut ok, mut worst, mut total) = (0, 0u8, 0.0f64);
    let mut times = Vec::new();
    for (i, path) in files.iter().enumerate() {
        let bytes = std::fs::read(path).unwrap();
        let start = Instant::now();
        let image = decode(&bytes, &DecodeOptions::default());
        let elapsed = start.elapsed().as_secs_f64();
        let reference = ["ppm", "pgm"]
            .iter()
            .map(|e| path.with_extension(e))
            .find(|p| p.exists())
            .unwrap();
        let (w, h, samples) = pnm(&std::fs::read(reference).unwrap());
        match image {
            Ok(image)
                if (image.width, image.height) == (w, h)
                    && image.samples.len() == samples.len() =>
            {
                let m = image
                    .samples
                    .iter()
                    .zip(&samples)
                    .map(|(a, b)| a.abs_diff(*b))
                    .max()
                    .unwrap_or(0);
                worst = worst.max(m);
                if m <= 1 {
                    ok += 1;
                } else {
                    println!("img-{:02}: diferencia máxima {m}", i + 1);
                }
                total += elapsed;
                times.push(elapsed);
            }
            Ok(image) => println!(
                "img-{:02}: dimensiones {}x{} vs {w}x{h}",
                i + 1,
                image.width,
                image.height
            ),
            Err(e) => println!("img-{:02}: error {e}", i + 1),
        }
    }
    times.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let median = times.get(times.len() / 2).copied().unwrap_or(0.0);
    println!("imágenes {} · ±1: {ok} · diferencia máxima {worst} · total {total:.2} s · mediana {:.0} ms", files.len(), median * 1000.0);
    assert_eq!(ok, files.len());
}
