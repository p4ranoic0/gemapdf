//! Oráculo independiente: sólo usa PDF público, no el intérprete ni métricas de gema-edit.
use gema_edit::{redact_text_regions, PageRedactionStatus, TextRegion};
use lopdf::{content::Content, dictionary, Document, Object};
use std::time::Instant;
#[path = "../src/test_support.rs"]
mod support;
use support::Fixture;

struct Random(u64);
impl Random {
    fn pick(&mut self, count: u32) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 32) as u32) % count
    }
}
#[derive(Clone, Copy)]
struct Glyph {
    code: u8,
    bounds: [f64; 4],
    probe: [f64; 2],
}
fn union(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ]
}
fn selection(glyphs: &[Glyph]) -> TextRegion {
    let bounds = glyphs.iter().fold(
        [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ],
        |b, g| {
            union(
                union(b, g.bounds),
                [g.probe[0], g.probe[1], g.probe[0], g.probe[1]],
            )
        },
    );
    TextRegion {
        id: "property".into(),
        page: 0,
        x: bounds[0] - 0.3,
        y: bounds[1] - 0.3,
        width: bounds[2] - bounds[0] + 0.6,
        height: bounds[3] - bounds[1] + 0.6,
    }
}
fn touches(g: &Glyph, r: &TextRegion) -> bool {
    g.bounds[0] <= r.x + r.width
        && g.bounds[2] >= r.x
        && g.bounds[1] <= r.y + r.height
        && g.bounds[3] >= r.y
}
fn surviving_codes(pdf: &[u8]) -> Vec<u8> {
    let doc = Document::load_mem(pdf).unwrap();
    let mut codes = Vec::new();
    // Incluye streams huérfanos: no basta con que deje de dibujarse el glifo.
    for object in doc.objects.values() {
        let Object::Stream(stream) = object else {
            continue;
        };
        let content = Content::decode(&stream.get_plain_content().unwrap()).unwrap();
        for op in content.operations {
            match op.operator.as_str() {
                "Tj" | "'" => codes.extend_from_slice(op.operands[0].as_str().unwrap()),
                "\"" => codes.extend_from_slice(op.operands[2].as_str().unwrap()),
                "TJ" => {
                    for item in op.operands[0].as_array().unwrap() {
                        if let Object::String(bytes, _) = item {
                            codes.extend_from_slice(bytes);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    codes
}

#[test]
fn round_d_two_thousand_independent_ink_cases() {
    const CASES: usize = 2000;
    let started = Instant::now();
    let mut random = Random(0x2026_1222_1b03_5eed);
    let mut redacted = 0;
    let mut redacted_with_hits = 0;
    let mut redacted_with_hits_and_survivors = 0;
    for case in 0..CASES {
        let tf = match random.pick(10) {
            0 => -12.,
            1 => 0.,
            _ => [8., 10., 12., 16., 22.][random.pick(5) as usize],
        };
        let tz = match random.pick(10) {
            0 => 0.,
            1 => -100.,
            _ => [50., 75., 100., 125.][random.pick(4) as usize],
        };
        let tc = [-2., 0., 4., 6., 10., 18.][random.pick(6) as usize];
        let tw = [0., 4., 12., 25.][random.pick(4) as usize];
        let ts = [-30., -3., 0., 5., 60.][random.pick(5) as usize];
        let angle = [0, 0, 0, 0, 90, 180, 270, 30][random.pick(8) as usize];
        let (a, b, c, d): (f32, f32, f32, f32) = match angle {
            90 => (0., 1., -1., 0.),
            180 => (-1., 0., 0., -1.),
            270 => (0., -1., 1., 0.),
            30 => (0.8660254, 0.5, -0.5, 0.8660254),
            _ => (1., 0., 0., 1.),
        };
        let custom = random.pick(4) == 0;
        let transform = |x: f64, y: f64| {
            [
                120. + f64::from(a) * x + f64::from(c) * y,
                400. + f64::from(b) * x + f64::from(d) * y,
            ]
        };
        let mut text_x = 0.;
        let mut items = String::new();
        let mut glyphs = Vec::new();
        for index in 0..16u8 {
            let code = if index == 7 { b' ' } else { b'A' + index };
            // Courier tiene avance 600/1000 em. El oráculo no incluye Tc/Tw
            // en la tinta; sí los incluye, junto al kerning, al colocar el siguiente.
            let width = 0.6 * tf * tz / 100.;
            let top = if custom { 0.75 } else { 0.805 };
            let bottom = if custom { -0.2 } else { -0.25 };
            let corners = [
                (text_x, ts + bottom * tf),
                (text_x + width, ts + bottom * tf),
                (text_x, ts + top * tf),
                (text_x + width, ts + top * tf),
            ];
            let mut bounds = [
                f64::INFINITY,
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::NEG_INFINITY,
            ];
            for (x, y) in corners {
                let [x, y] = transform(x, y);
                bounds = union(bounds, [x, y, x, y]);
            }
            let advance = (0.6 * tf + tc + if code == b' ' { tw } else { 0. }) * tz / 100.;
            glyphs.push(Glyph {
                code,
                bounds,
                probe: transform(text_x + advance / 2., ts + 0.3 * tf.abs()),
            });
            let kern = [-120, -40, 0, 30, 90][random.pick(5) as usize];
            items.push_str(&format!("({}) {kern} ", char::from(code)));
            text_x += advance - f64::from(kern) / 1000. * tf * tz / 100.;
        }
        let regions = match case % 6 {
            0 => vec![selection(&glyphs)],
            1 => vec![selection(&glyphs[..6])],
            2 => vec![selection(&glyphs[5..11])],
            3 => vec![selection(&glyphs[1..4]), selection(&glyphs[10..14])],
            4 => {
                let g = glyphs[15];
                let b = g.bounds;
                vec![TextRegion {
                    id: "sliver".into(),
                    page: 0,
                    x: b[0],
                    y: b[1] + (b[3] - b[1]) * 0.8,
                    width: (b[2] - b[0]).max(0.1),
                    height: ((b[3] - b[1]) * 0.15).max(0.1),
                }]
            }
            _ => vec![TextRegion {
                id: "outside".into(),
                page: 0,
                x: 10.,
                y: 10.,
                width: 1.,
                height: 1.,
            }],
        };
        let mut f = Fixture::new();
        let page = f.text_page(format!("BT /F1 {tf} Tf {tc} Tc {tw} Tw {tz} Tz {ts} Ts {a} {b} {c} {d} 120 400 Tm [{items}] TJ ET").as_bytes());
        if matches!(angle, 90 | 180 | 270) {
            f.doc.get_dictionary_mut(page).unwrap().set("Rotate", angle);
        }
        let font = if custom {
            let descriptor = if case % 2 == 0 {
                dictionary! { "Ascent" => 0, "Descent" => -100 }
            } else {
                dictionary! { "FontBBox" => vec![0.into(),0.into(),0.into(),0.into()] }
            };
            dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "OracleMono", "FirstChar" => 32, "Widths" => vec![Object::Integer(600); 96], "FontDescriptor" => descriptor }
        } else {
            dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Courier" }
        };
        f.doc.get_dictionary_mut(page).unwrap().set(
            "Resources",
            dictionary! { "Font" => dictionary! { "F1" => font } },
        );
        let input = f.bytes();
        let result = redact_text_regions(&input, &regions).unwrap();
        if result.pages[0].status != PageRedactionStatus::Redacted {
            assert_eq!(result.output, input);
            continue;
        }
        redacted += 1;
        let survivors = surviving_codes(&result.output);
        let hits: Vec<_> = glyphs
            .iter()
            .filter(|g| g.code != b' ' && regions.iter().any(|r| touches(g, r)))
            .collect();
        if !hits.is_empty() {
            redacted_with_hits += 1;
            if !survivors.is_empty() {
                redacted_with_hits_and_survivors += 1;
            }
        }
        for glyph in hits {
            assert!(!survivors.contains(&glyph.code), "caso={case} glifo={} tf={tf} tz={tz} tc={tc} tw={tw} ts={ts} angle={angle} bounds={:?} regions={regions:?}", char::from(glyph.code), glyph.bounds);
        }
    }
    eprintln!("INK_PROPERTY cases={CASES} redacted={redacted} with_hits={redacted_with_hits} with_hits_and_survivors={redacted_with_hits_and_survivors} elapsed={:?}", started.elapsed());
    assert!(redacted >= CASES / 4, "sólo {redacted} Redacted");
    assert!(
        redacted_with_hits >= CASES / 5,
        "sólo {redacted_with_hits} censuras efectivas"
    );
    assert!(
        redacted_with_hits_and_survivors >= CASES / 20,
        "sólo {redacted_with_hits_and_survivors} censuras parciales"
    );
    assert!(started.elapsed().as_secs_f64() < 10.);
}
