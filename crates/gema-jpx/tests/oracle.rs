//! Pixel comparison against OpenJPEG (`opj_decompress`). Skipped, with a note,
//! when the tool is not installed (CI); `robustness.rs` pins verified samples.
use gema_jpx::{decode, DecodeOptions};
use std::path::{Path, PathBuf};
use std::process::Command;

const PROFILE: &[&str] = &[
    "grad-257x131",
    "text-640x480",
    "gray-200x100",
    "tiny-1x1",
    "wide-65x1",
    "layers",
    "rlcp-rgb",
    "rlcp-cmyk.j2k",
    "rpcl",
    "rpcl-layers",
    "pcrl-layers",
    "cprl-layers",
    "rev53",
    "tiles",
    "tiles-rgb",
    "parts-rgb",
    "parts-cmyk.j2k",
    "parts-cmyk-32.j2k",
    "odd-tiles-rgb",
    "shifted-tiles-rgb",
    "parts-rgb-rev",
    "parts-cmyk-rev.j2k",
];

fn tool() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("OPJ_DECOMPRESS") {
        let path = PathBuf::from(path);
        return path.exists().then_some(path);
    }
    let homebrew = PathBuf::from("/opt/homebrew/bin/opj_decompress");
    if homebrew.is_file() {
        return Some(homebrew);
    }
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|dir| dir.join("opj_decompress"))
            .find(|path| path.is_file())
    })
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(if name.ends_with(".j2k") {
            name.to_owned()
        } else {
            format!("{name}.jp2")
        })
}

/// Decodes with OpenJPEG into a PNM and returns (width, height, components, samples).
fn reference(tool: &Path, name: &str, reduce: u8, comps: u8) -> (u32, u32, u8, Vec<u8>) {
    let dir = std::env::temp_dir().join(format!(
        "gema-jpx-oracle-{}-{name}-{reduce}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join(match comps {
        1 => "o.pgm",
        4 => "o.raw",
        _ => "o.ppm",
    });
    let result = Command::new(tool)
        .arg("-i")
        .arg(fixture(name))
        .arg("-o")
        .arg(&out)
        .arg("-r")
        .arg(reduce.to_string())
        .arg("-quiet")
        .output()
        .unwrap();
    assert!(result.status.success(), "opj_decompress {name}: {result:?}");
    let bytes = std::fs::read(&out).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    if comps == 4 {
        // RAW unsigned 8-bit output is planar. Source dimensions are fixed
        // independently by make.sh; compare every channel, including K.
        let (w, h) = if name.starts_with("parts-") {
            (400u32, 320u32)
        } else {
            (257, 131)
        };
        let (w, h) = (w.div_ceil(1 << reduce), h.div_ceil(1 << reduce));
        let pixels = (w * h) as usize;
        assert_eq!(bytes.len(), pixels * 4);
        let mut samples = Vec::with_capacity(bytes.len());
        for i in 0..pixels {
            for c in 0..4 {
                samples.push(bytes[c * pixels + i]);
            }
        }
        return (w, h, 4, samples);
    }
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
    pos += 1;
    let c = if fields[0] == "P5" { 1 } else { 3 };
    (
        fields[1].parse().unwrap(),
        fields[2].parse().unwrap(),
        c,
        bytes[pos..].to_vec(),
    )
}

fn compare(name: &str, reduce: u8) {
    let Some(tool) = tool() else {
        eprintln!("opj_decompress no está instalado: se omite {name}");
        return;
    };
    let bytes = std::fs::read(fixture(name)).unwrap();
    let image = decode(
        &bytes,
        &DecodeOptions {
            discard_levels: reduce,
            ..Default::default()
        },
    )
    .unwrap();
    let (w, h, c, samples) = reference(&tool, name, reduce, image.components);
    assert_eq!(
        (image.width, image.height, image.components),
        (w, h, c),
        "{name} r{reduce}"
    );
    assert_eq!(
        image.samples.len(),
        samples.len(),
        "{name} r{reduce}: largo"
    );
    let worst = image
        .samples
        .iter()
        .zip(&samples)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap_or(0);
    let over = image
        .samples
        .iter()
        .zip(&samples)
        .filter(|(a, b)| a.abs_diff(**b) > 1)
        .count();
    let exact = image
        .samples
        .iter()
        .zip(&samples)
        .filter(|(a, b)| a == b)
        .count();
    eprintln!(
        "{name} r{reduce}: {}x{} máx {worst}, idénticas {exact}/{}",
        w,
        h,
        samples.len()
    );
    let pin = image
        .samples
        .iter()
        .fold(0xcbf2_9ce4_8422_2325u64, |h, &b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        });
    eprintln!("{name} r{reduce}: pin {pin:#x}");
    if worst > 1 {
        for (i, (got, expected)) in image
            .samples
            .iter()
            .zip(&samples)
            .enumerate()
            .filter(|(_, (a, b))| a.abs_diff(**b) > 1)
            .take(12)
        {
            eprintln!(
                "pixel {},{} channel {}: {got} vs {expected}",
                (i / c as usize) % w as usize,
                (i / c as usize) / w as usize,
                i % c as usize
            );
        }
    }
    assert!(
        worst <= 1,
        "{name} r{reduce}: diferencia máxima {worst}, {over} muestras > 1"
    );
}

#[test]
fn matches_opj_decompress_on_profile_fixtures() {
    for name in PROFILE {
        compare(name, 0);
    }
}

#[test]
fn reduced_resolution_matches() {
    for reduce in [1, 2, 5] {
        compare("grad-257x131", reduce);
        compare("text-640x480", reduce);
        compare("layers", reduce);
        compare("rlcp-rgb", reduce);
        compare("rlcp-cmyk.j2k", reduce);
        compare("rpcl-layers", reduce);
        compare("pcrl-layers", reduce);
        compare("cprl-layers", reduce);
        for name in [
            "rev53",
            "tiles",
            "tiles-rgb",
            "parts-rgb",
            "parts-cmyk.j2k",
            "parts-cmyk-32.j2k",
            "odd-tiles-rgb",
            "shifted-tiles-rgb",
            "parts-rgb-rev",
            "parts-cmyk-rev.j2k",
            "singletons-rev",
        ] {
            compare(name, reduce);
        }
    }
}
