use gema_edit::{
    edit_images, list_images, EditError, EditOptions, ImageEdit, ImageEditStatus as Status, Rect,
};
use lopdf::{dictionary, Dictionary, Document, Object, ObjectId, Stream};

const DRAW: &[u8] = b"q 100 0 0 50 10 20 cm /Im0 Do Q";
const OLD: Rect = Rect {
    x: 10.,
    y: 20.,
    width: 100.,
    height: 50.,
};
const TARGET: Rect = Rect {
    x: 70.,
    y: 90.,
    width: 100.,
    height: 50.,
};
const PIXELS: &[u8] = b"private-seal-image-payload-0123456789";

struct Fixture {
    doc: Document,
    pages: ObjectId,
    image: ObjectId,
    ids: Vec<ObjectId>,
}
impl Fixture {
    fn new(content: &[u8]) -> Self {
        let mut doc = Document::with_version("1.5");
        let pages = doc.new_object_id();
        let image = doc.add_object(Stream::new(
            dictionary! {
                "Type"=>"XObject", "Subtype"=>"Image", "Width"=>PIXELS.len() as i64,
                "Height"=>1, "BitsPerComponent"=>8, "ColorSpace"=>"DeviceGray"
            },
            PIXELS.to_vec(),
        ));
        let root = doc.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages});
        doc.trailer.set("Root", root);
        doc.objects.insert(
            pages,
            Object::Dictionary(
                dictionary! {"Type"=>"Pages","Kids"=>Vec::<Object>::new(),"Count"=>0},
            ),
        );
        let mut f = Self {
            doc,
            pages,
            image,
            ids: vec![],
        };
        f.page(content);
        f
    }
    fn resources(&self) -> Dictionary {
        dictionary! {"XObject"=>dictionary! {"Im0"=>self.image}}
    }
    fn page(&mut self, content: &[u8]) -> ObjectId {
        let contents = self
            .doc
            .add_object(Stream::new(dictionary! {}, content.to_vec()));
        let page = self.doc.add_object(dictionary! {"Type"=>"Page","Parent"=>self.pages,
            "MediaBox"=>vec![0.into(),0.into(),612.into(),792.into()],"Resources"=>self.resources(),"Contents"=>contents});
        self.ids.push(page);
        let pages = self.doc.get_dictionary_mut(self.pages).unwrap();
        pages.set("Count", self.ids.len() as i64);
        pages.set(
            "Kids",
            self.ids
                .iter()
                .map(|id| Object::Reference(*id))
                .collect::<Vec<_>>(),
        );
        page
    }
    fn bytes(&mut self) -> Vec<u8> {
        let mut out = vec![];
        self.doc.save_to(&mut out).unwrap();
        out
    }
    fn form(&mut self, raw: &[u8], own_resources: bool) -> ObjectId {
        let mut dict = dictionary! {"Type"=>"XObject","Subtype"=>"Form","BBox"=>vec![0.into(),0.into(),100.into(),100.into()]};
        if own_resources {
            dict.set("Resources", self.resources());
        }
        let form = self.doc.add_object(Stream::new(dict, raw.to_vec()));
        let mut resources = self.resources();
        resources
            .get_mut(b"XObject")
            .unwrap()
            .as_dict_mut()
            .unwrap()
            .set("Fm0", form);
        self.doc
            .get_dictionary_mut(self.ids[0])
            .unwrap()
            .set("Resources", resources);
        form
    }
}
fn opts() -> EditOptions {
    EditOptions::default()
}
fn request(index: u32, expected: Rect, target: Option<Rect>) -> ImageEdit {
    ImageEdit {
        page: 0,
        index,
        expected,
        target,
    }
}
fn single(input: &[u8], expected: Rect, target: Option<Rect>) -> gema_edit::ImageEditResult {
    edit_images(input, &[request(0, expected, target)], &opts()).unwrap()
}
fn rect_eq(actual: Rect, expected: Rect) {
    for (a, b) in [actual.x, actual.y, actual.width, actual.height]
        .into_iter()
        .zip([expected.x, expected.y, expected.width, expected.height])
    {
        assert!((a - b).abs() < 0.01, "{actual:?} != {expected:?}");
    }
}
fn content(output: &[u8], number: u32) -> Vec<u8> {
    let d = Document::load_mem(output).unwrap();
    let mut raw = Vec::new();
    for (i, id) in d
        .get_page_contents(d.get_pages()[&number])
        .into_iter()
        .enumerate()
    {
        if i > 0 {
            raw.push(b'\n');
        }
        let stream = d.get_object(id).unwrap().as_stream().unwrap();
        if stream.dict.has(b"Filter") {
            raw.extend(stream.decompressed_content().unwrap());
        } else {
            raw.extend_from_slice(&stream.content);
        }
    }
    raw
}

#[test]
fn list_axis_aligned_image_rect() {
    let input = Fixture::new(DRAW).bytes();
    let list = list_images(&input, &opts()).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].page, 0);
    assert_eq!(list[0].index, 0);
    assert_eq!(list[0].name.as_deref(), Some("Im0"));
    assert!(!list[0].inline);
    rect_eq(list[0].rect, OLD);
}

#[test]
fn shared_page_clip_with_flipped_image_and_crossed_marked_content() {
    let mut missing = Vec::new();
    for shared_clip in [false, true] {
        for flipped in [false, true] {
            for marked in [false, true] {
                let clip = if shared_clip {
                    "0 0 600 600 re W* n 1 1 2 2 re f"
                } else {
                    ""
                };
                let (open, cross, close) = if marked {
                    (
                        "/Span <</MCID 0>> BDC",
                        "EMC /Figure <</MCID 1>> BDC",
                        "EMC",
                    )
                } else {
                    ("", "", "")
                };
                let (height, y) = if flipped { (-50, 70) } else { (50, 20) };
                let raw = format!(
                    "q {clip} {open} q 2 0 0 2 5 7 cm q 100 0 0 {height} 10 {y} cm \
                     {cross} /Im0 Do Q Q {close} Q"
                );
                let input = Fixture::new(raw.as_bytes()).bytes();
                let images = list_images(&input, &opts()).unwrap();
                if images.len() != 1 {
                    missing.push((shared_clip, flipped, marked));
                    continue;
                }
                let old = Rect {
                    x: 25.,
                    y: 47.,
                    width: 200.,
                    height: 100.,
                };
                rect_eq(images[0].rect, old);
                for target in [
                    Rect {
                        x: old.x + 10.,
                        y: old.y - 10.,
                        ..old
                    },
                    Rect {
                        x: 30.,
                        y: 40.,
                        width: 240.,
                        height: 80.,
                    },
                ] {
                    let result = single(&input, old, Some(target));
                    assert_eq!(result.report.edits[0].status, Status::Applied);
                    rect_eq(
                        list_images(&result.output, &opts()).unwrap()[0].rect,
                        target,
                    );
                    // Sólo se envuelve el Do: cm (incluido su signo), tags y
                    // operadores ajenos quedan literalmente intactos.
                    let after = content(&result.output, 1);
                    let start = raw.find("/Im0 Do").unwrap();
                    assert!(after.starts_with(&raw.as_bytes()[..start]));
                    assert!(after.ends_with(&raw.as_bytes()[start + 7..]));
                }
                let deleted = single(&input, old, None);
                assert_eq!(deleted.report.edits[0].status, Status::Applied);
                assert!(list_images(&deleted.output, &opts()).unwrap().is_empty());
                assert_eq!(
                    content(&deleted.output, 1),
                    raw.replace("/Im0 Do", "\n").as_bytes()
                );
            }
        }
    }
    assert!(
        missing.is_empty(),
        "omitted (shared_clip, flipped, marked): {missing:?}"
    );
}

#[test]
fn shared_rectangle_keeps_destination_inside_clip() {
    // Dos clips heredados: la caja permitida es su intersección, no la unión.
    let raw = [
        b"q 0 0 300 300 re W n 1 1 2 2 re f q 0 0 200 200 re W* n 1 1 2 2 re f ".as_slice(),
        DRAW,
        b" Q Q",
    ]
    .concat();
    let input = Fixture::new(&raw).bytes();
    rect_eq(list_images(&input, &opts()).unwrap()[0].rect, OLD);
    for target in [
        Rect { x: -1., ..OLD },
        Rect { y: -1., ..OLD },
        Rect { x: 101., ..OLD },
        Rect { y: 151., ..OLD },
        Rect { width: 191., ..OLD },
        Rect {
            height: 181.,
            ..OLD
        },
    ] {
        let result = single(&input, OLD, Some(target));
        assert_eq!(result.report.edits[0].status, Status::SkippedClipped);
        assert_eq!(result.output, input);
    }
    // Los bordes exactos se admiten; una segunda edición usa el nuevo rect.
    let target = Rect {
        x: 0.,
        y: 0.,
        width: 200.,
        height: 200.,
    };
    let moved = single(&input, OLD, Some(target));
    assert_eq!(moved.report.edits[0].status, Status::Applied);
    rect_eq(list_images(&moved.output, &opts()).unwrap()[0].rect, target);
    let again = single(&moved.output, target, Some(OLD));
    assert_eq!(again.report.edits[0].status, Status::Applied);
    rect_eq(list_images(&again.output, &opts()).unwrap()[0].rect, OLD);
}

#[test]
fn shared_nonrectangular_clip_bounds_do_not_prove_containment() {
    for clip in [
        "0 0 m 300 0 l 300 300 l h W n",          // triángulo
        "0 0 300 300 re 10 20 100 50 re W* n",    // hueco
        "0 0 m 300 0 300 0 300 300 c h W n",      // curva
        "q 1 1 -1 1 150 0 cm 0 0 150 150 re W n", // rect girado
    ] {
        let end = if clip.starts_with('q') { "Q Q" } else { "Q" };
        let raw = format!("q {clip} 1 1 2 2 re f q 100 0 0 50 10 20 cm /Im0 Do Q {end}");
        let input = Fixture::new(raw.as_bytes()).bytes();
        assert!(list_images(&input, &opts()).unwrap().is_empty(), "{clip}");
        assert_eq!(
            single(&input, OLD, Some(TARGET)).report.edits[0].status,
            Status::SkippedClipped
        );
    }
}

#[test]
fn ascii85_flate_content_lists_and_moves_image() {
    let mut fixture = Fixture::new(DRAW);
    let id = fixture.doc.get_page_contents(fixture.ids[0])[0];
    // Python: base64.a85encode(zlib.compress(DRAW)) + b"~>".
    fixture.doc.objects.insert(id, Stream::new(dictionary! {
        "Filter" => vec![Object::Name(b"ASCII85Decode".to_vec()), Object::Name(b"FlateDecode".to_vec())],
        "DecodeParms" => vec![Object::Null, Object::Null]
    }, br#"Gap9`0JkI[!'sNc+B-+t5Tr-h6/OKM5f"aR+V4W`hZgF~>"#.to_vec()).into());
    let input = fixture.bytes();
    let list = list_images(&input, &opts()).unwrap();
    assert_eq!(list.len(), 1);
    rect_eq(list[0].rect, OLD);
    let result = single(&input, OLD, Some(TARGET));
    assert_eq!(result.report.edits[0].status, Status::Applied);
    rect_eq(
        list_images(&result.output, &opts()).unwrap()[0].rect,
        TARGET,
    );
    let decoded = lopdf::content::Content::decode(&content(&result.output, 1)).unwrap();
    assert_eq!(
        decoded
            .operations
            .iter()
            .filter(|op| op.operator == "Do")
            .count(),
        1
    );
    let output = Document::load_mem(&result.output).unwrap();
    let stream = output
        .get_object(output.get_page_contents(output.get_pages()[&1])[0])
        .unwrap()
        .as_stream()
        .unwrap();
    assert!(!stream.dict.has(b"Filter"));
    assert!(!stream.dict.has(b"DecodeParms"));
}

#[test]
fn unreadable_page_does_not_hide_other_pages() {
    for malformed in [false, true] {
        let mut fixture = Fixture::new(DRAW);
        fixture.page(DRAW);
        let id = fixture.doc.get_page_contents(fixture.ids[0])[0];
        let stream = fixture
            .doc
            .get_object_mut(id)
            .unwrap()
            .as_stream_mut()
            .unwrap();
        if malformed {
            // Ni siquiera se lista la invocación válida anterior al error.
            stream.set_content([DRAW, b" (unterminated"].concat());
        } else {
            stream.dict.set("Filter", "LZWDecode");
        }
        let input = fixture.bytes();
        let list = list_images(&input, &opts()).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!((list[0].page, list[0].index), (1, 0));
        rect_eq(list[0].rect, OLD);

        let mut good_page = request(0, OLD, Some(TARGET));
        good_page.page = 1;
        let result = edit_images(
            &input,
            &[
                request(0, OLD, Some(TARGET)),
                good_page,
                request(0, OLD, None),
            ],
            &opts(),
        )
        .unwrap();
        assert_eq!(
            result
                .report
                .edits
                .iter()
                .map(|edit| edit.status)
                .collect::<Vec<_>>(),
            vec![
                Status::SkippedContent,
                Status::Applied,
                Status::SkippedContent
            ]
        );
        let list = list_images(&result.output, &opts()).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].page, 1);
        rect_eq(list[0].rect, TARGET);
    }
}
#[test]
fn same_xobject_drawn_twice_gets_two_indices() {
    let input = Fixture::new(&[DRAW, b"\n", DRAW].concat()).bytes();
    let list = list_images(&input, &opts()).unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!((list[0].index, list[1].index), (0, 1));
    assert_eq!(list[0].name, list[1].name);
}
#[test]
fn inline_image_is_listed_and_movable() {
    // EI forma parte del binario: no debe truncarlo por buscar un marcador.
    let inline = b"BI /W 6 /H 1 /BPC 8 /CS /G ID x EI y EI";
    let raw = [b"q 100 0 0 50 10 20 cm ".as_slice(), inline, b" Q"].concat();
    let input = Fixture::new(&raw).bytes();
    let list = list_images(&input, &opts()).unwrap();
    assert!(list[0].inline);
    assert_eq!(list[0].name, None);
    rect_eq(list[0].rect, OLD);
    let result = single(&input, OLD, Some(TARGET));
    assert_eq!(result.report.edits[0].status, Status::Applied);
    rect_eq(
        list_images(&result.output, &opts()).unwrap()[0].rect,
        TARGET,
    );
    assert!(content(&result.output, 1)
        .windows(inline.len())
        .any(|w| w == inline));
}
#[test]
fn move_then_list_returns_target() {
    let result = single(&Fixture::new(DRAW).bytes(), OLD, Some(TARGET));
    assert_eq!(result.report.edits[0].status, Status::Applied);
    rect_eq(
        list_images(&result.output, &opts()).unwrap()[0].rect,
        TARGET,
    );
}
#[test]
fn resize_then_list_returns_target() {
    let target = Rect {
        width: 17.25,
        height: 91.75,
        ..TARGET
    };
    let result = single(&Fixture::new(DRAW).bytes(), OLD, Some(target));
    rect_eq(
        list_images(&result.output, &opts()).unwrap()[0].rect,
        target,
    );
}
#[test]
fn rotated_ctm_image_moves_to_target() {
    for raw in [
        b"q 0 100 -50 0 200 20 cm /Im0 Do Q".as_slice(),
        b"q 80 40 30 60 -10 17 cm /Im0 Do Q",
        b"q -100 0 25 50 120 20 cm /Im0 Do Q",
        b"q 1 0.25 0.3 1 7 8 cm q 90 5 3 40 10 20 cm /Im0 Do Q Q",
    ] {
        let input = Fixture::new(raw).bytes();
        let old = list_images(&input, &opts()).unwrap()[0].rect;
        let target = Rect {
            width: 42.5,
            height: 73.25,
            ..TARGET
        };
        let result = single(&input, old, Some(target));
        assert_eq!(result.report.edits[0].status, Status::Applied);
        rect_eq(
            list_images(&result.output, &opts()).unwrap()[0].rect,
            target,
        );
    }
}
#[test]
fn image_bytes_unchanged_after_move() {
    let mut fixture = Fixture::new(DRAW);
    let stream = fixture
        .doc
        .get_object_mut(fixture.image)
        .unwrap()
        .as_stream_mut()
        .unwrap();
    stream.set_content(PIXELS.repeat(100));
    stream.dict.set("Width", (PIXELS.len() * 100) as i64);
    stream.compress().unwrap();
    assert!(stream.dict.has(b"Filter"));
    let input = fixture.bytes();
    let before = Document::load_mem(&input).unwrap();
    for target in [
        TARGET,
        Rect {
            width: 21.,
            height: 15.,
            ..TARGET
        },
    ] {
        let result = single(&input, OLD, Some(target));
        let after = Document::load_mem(&result.output).unwrap();
        assert_eq!(
            before.get_object(fixture.image).unwrap(),
            after.get_object(fixture.image).unwrap()
        );
    }
}
#[test]
fn delete_removes_invocation_and_orphan_object() {
    let mut fixture = Fixture::new(DRAW);
    let image = fixture.image;
    let result = single(&fixture.bytes(), OLD, None);
    let after = Document::load_mem(&result.output).unwrap();
    assert_eq!(result.report.edits[0].status, Status::Applied);
    assert!(result.report.edits[0].bytes_removed);
    assert!(!after.objects.contains_key(&image));
    assert!(!content(&result.output, 1).windows(2).any(|w| w == b"Do"));
    assert!(!result.output.windows(PIXELS.len()).any(|w| w == PIXELS));
    let resources = after
        .get_dictionary(fixture.ids[0])
        .unwrap()
        .get(b"Resources")
        .unwrap()
        .as_dict()
        .unwrap();
    assert!(!resources
        .get(b"XObject")
        .unwrap()
        .as_dict()
        .unwrap()
        .has(b"Im0"));
}
#[test]
fn delete_keeps_object_when_used_elsewhere() {
    for shared in [false, true] {
        let mut fixture = Fixture::new(DRAW);
        fixture.page(DRAW);
        if shared {
            let stream = fixture
                .doc
                .get_dictionary(fixture.ids[0])
                .unwrap()
                .get(b"Contents")
                .unwrap()
                .clone();
            fixture
                .doc
                .get_dictionary_mut(fixture.ids[1])
                .unwrap()
                .set("Contents", stream);
        }
        let input = fixture.bytes();
        let result = single(&input, OLD, None);
        assert!(!result.report.edits[0].bytes_removed);
        let after = Document::load_mem(&result.output).unwrap();
        assert!(after.objects.contains_key(&fixture.image));
        assert_eq!(content(&result.output, 2), DRAW);
        assert_eq!(list_images(&result.output, &opts()).unwrap().len(), 1);
    }
}
#[test]
fn stale_expected_rect_is_skipped() {
    let input = Fixture::new(DRAW).bytes();
    for expected in [
        Rect { x: 10.51, ..OLD },
        Rect {
            width: 100.51,
            ..OLD
        },
    ] {
        let result = single(&input, expected, Some(TARGET));
        assert_eq!(result.report.edits[0].status, Status::SkippedStaleSelection);
        assert_eq!(result.output, input);
    }
    let result = single(
        &input,
        Rect {
            x: 10.5,
            width: 99.5,
            ..OLD
        },
        Some(TARGET),
    );
    assert_eq!(result.report.edits[0].status, Status::Applied);
}
#[test]
fn image_inside_form_is_not_listed() {
    let mut fixture = Fixture::new(b"/Fm0 Do");
    fixture.form(DRAW, true);
    assert!(list_images(&fixture.bytes(), &opts()).unwrap().is_empty());
}
#[test]
fn invalid_target_rect_is_skipped() {
    let input = Fixture::new(DRAW).bytes();
    for target in [
        Rect {
            width: 0.,
            ..TARGET
        },
        Rect {
            height: -1.,
            ..TARGET
        },
        Rect {
            x: f64::NAN,
            ..TARGET
        },
        Rect {
            width: f64::INFINITY,
            ..TARGET
        },
        Rect {
            x: f64::MAX,
            width: f64::MAX,
            ..TARGET
        },
    ] {
        let result = single(&input, OLD, Some(target));
        assert_eq!(result.report.edits[0].status, Status::SkippedInvalidRect);
        assert_eq!(result.output, input);
    }
}
#[test]
fn signed_document_reports_signature() {
    let mut fixture = Fixture::new(DRAW);
    fixture.doc.catalog_mut().unwrap().set(
        "AcroForm",
        dictionary! {"SigFlags"=>1,"Fields"=>vec![Object::Dictionary(dictionary! {"FT"=>"Sig"})]},
    );
    fixture
        .doc
        .catalog_mut()
        .unwrap()
        .set("Perms", dictionary! {});
    let result = single(&fixture.bytes(), OLD, Some(TARGET));
    assert!(result.report.signature.sig_flags);
    assert!(result.report.signature.sig_field);
    assert!(result.report.signature.perms);
    assert!(result.report.modified);
}
#[test]
fn other_page_content_untouched() {
    let prefix = b"% untouched\nBT /F1 12 Tf (text \\( /Im0 Do) Tj ET\nq 100 0 0 50 10 20 cm";
    let suffix = b" Q\n0.5000 2.000 m 3 4 l S % end\n";
    let raw = [prefix.as_slice(), b"/Im0 Do", suffix].concat();
    let mut fixture = Fixture::new(&raw);
    fixture.page(b"BT (other page) Tj ET\n0 0 m S");
    let input = fixture.bytes();
    let result = single(&input, OLD, Some(TARGET));
    let after = content(&result.output, 1);
    assert!(after.starts_with(prefix));
    assert!(after.ends_with(suffix));
    let middle = &after[prefix.len()..after.len() - suffix.len()];
    assert!(middle.windows(7).any(|w| w == b"/Im0 Do"));
    assert_eq!(content(&result.output, 2), content(&input, 2));
    rect_eq(
        list_images(&result.output, &opts()).unwrap()[0].rect,
        TARGET,
    );
}

#[test]
fn original_indices_across_contents_array_and_batch() {
    let mut fixture = Fixture::new(b"q 100 0 0 50 10 20 cm /Im0 Do");
    let first = fixture.doc.get_page_contents(fixture.ids[0])[0];
    let second = fixture.doc.add_object(Stream::new(
        dictionary! {},
        b"Q\nq 20 0 0 30 4 5 cm /Im0 Do Q".to_vec(),
    ));
    let array = fixture
        .doc
        .add_object(vec![Object::Reference(first), Object::Reference(second)]);
    fixture
        .doc
        .get_dictionary_mut(fixture.ids[0])
        .unwrap()
        .set("Contents", array);
    let input = fixture.bytes();
    let images = list_images(&input, &opts()).unwrap();
    assert_eq!(images.len(), 2);
    let result = edit_images(
        &input,
        &[
            request(0, OLD, None),
            request(1, images[1].rect, Some(TARGET)),
        ],
        &opts(),
    )
    .unwrap();
    assert!(result
        .report
        .edits
        .iter()
        .all(|r| r.status == Status::Applied));
    assert!(!result.report.edits[0].bytes_removed);
    let list = list_images(&result.output, &opts()).unwrap();
    assert_eq!(list.len(), 1);
    rect_eq(list[0].rect, TARGET);
}
#[test]
fn delete_keeps_image_used_by_form_with_own_or_inherited_resources() {
    for own in [true, false] {
        let mut fixture = Fixture::new(&[DRAW, b" /Fm0 Do"].concat());
        fixture.form(DRAW, own);
        let result = single(&fixture.bytes(), OLD, None);
        assert!(!result.report.edits[0].bytes_removed);
        assert!(Document::load_mem(&result.output)
            .unwrap()
            .objects
            .contains_key(&fixture.image));
    }
}
#[test]
fn delete_all_uses_in_batch_removes_bytes_and_aliases() {
    let mut fixture = Fixture::new(&[DRAW, b" ", DRAW].concat());
    let alias = fixture.doc.add_object(Object::Reference(fixture.image));
    let map = fixture
        .doc
        .add_object(dictionary! {"Im0"=>alias,"UnusedAlias"=>fixture.image});
    let resources = fixture.doc.add_object(dictionary! {"XObject"=>map});
    fixture
        .doc
        .get_dictionary_mut(fixture.pages)
        .unwrap()
        .set("Resources", resources);
    fixture
        .doc
        .get_dictionary_mut(fixture.ids[0])
        .unwrap()
        .remove(b"Resources");
    let result = edit_images(
        &fixture.bytes(),
        &[request(0, OLD, None), request(1, OLD, None)],
        &opts(),
    )
    .unwrap();
    assert!(result.report.edits.iter().all(|r| r.bytes_removed));
    assert!(!Document::load_mem(&result.output)
        .unwrap()
        .objects
        .contains_key(&fixture.image));
}
#[test]
fn singular_matrix_is_skipped_but_deletion_works() {
    let input = Fixture::new(b"q 100 50 100 50 10 20 cm /Im0 Do Q").bytes();
    let old = list_images(&input, &opts()).unwrap()[0].rect;
    let result = single(&input, old, Some(TARGET));
    assert_eq!(result.report.edits[0].status, Status::SkippedSingularMatrix);
    assert_eq!(result.output, input);
    assert_eq!(
        single(&input, old, None).report.edits[0].status,
        Status::Applied
    );
}
#[test]
fn rotated_page_and_nonzero_media_origin_use_raw_user_coordinates() {
    let mut fixture = Fixture::new(DRAW);
    fixture
        .doc
        .get_dictionary_mut(fixture.pages)
        .unwrap()
        .set("Rotate", 90);
    fixture.doc.get_dictionary_mut(fixture.ids[0]).unwrap().set(
        "MediaBox",
        vec![100.into(), 200.into(), 700.into(), 900.into()],
    );
    let input = fixture.bytes();
    rect_eq(list_images(&input, &opts()).unwrap()[0].rect, OLD);
    let result = single(&input, OLD, Some(TARGET));
    rect_eq(
        list_images(&result.output, &opts()).unwrap()[0].rect,
        TARGET,
    );
}
#[test]
fn malformed_content_is_skipped_without_listing_a_partial_page() {
    for raw in [
        b"q /Im0 Do (unterminated".as_slice(),
        b"/Im0 Do 1 2 cm",
        b"/Im0 Do Q",
        b"/Im0 Do BI /W 1 ID no-end",
    ] {
        let input = Fixture::new(raw).bytes();
        assert!(list_images(&input, &opts()).unwrap().is_empty());
        let result = single(&input, OLD, None);
        assert_eq!(result.report.edits[0].status, Status::SkippedContent);
        assert_eq!(result.output, input);
    }
}
#[test]
fn missing_selection_and_duplicate_request_are_reported() {
    let input = Fixture::new(DRAW).bytes();
    let mut missing = request(0, OLD, None);
    missing.page = u32::MAX;
    let result = edit_images(
        &input,
        &[
            request(7, OLD, None),
            missing,
            request(0, OLD, Some(TARGET)),
            request(0, OLD, None),
        ],
        &opts(),
    )
    .unwrap();
    assert_eq!(
        result
            .report
            .edits
            .iter()
            .map(|r| r.status)
            .collect::<Vec<_>>(),
        vec![
            Status::SkippedNotFound,
            Status::SkippedNotFound,
            Status::Applied,
            Status::SkippedStaleSelection
        ]
    );
}
#[test]
fn budgets_are_enforced() {
    let input = Fixture::new(DRAW).bytes();
    let tiny = EditOptions {
        max_input_bytes: 1,
        ..opts()
    };
    assert!(matches!(
        list_images(&input, &tiny),
        Err(EditError::LimitExceeded(_))
    ));
    let tiny = EditOptions {
        max_decompressed_bytes: 1,
        ..opts()
    };
    assert!(matches!(
        edit_images(&input, &[request(0, OLD, None)], &tiny),
        Err(EditError::LimitExceeded(_))
    ));
    let tiny = EditOptions {
        max_content_operations: 1,
        ..opts()
    };
    assert!(list_images(&input, &tiny).unwrap().is_empty());
    assert_eq!(
        edit_images(&input, &[request(0, OLD, None)], &tiny)
            .unwrap()
            .report
            .edits[0]
            .status,
        Status::SkippedContent
    );
}
#[test]
fn inline_delete_drops_old_stream_but_keeps_shared_streams() {
    let raw = b"q 100 0 0 50 10 20 cm BI /W 3 /H 1 /BPC 8 /CS /G ID abc EI Q";
    for shared in [true, false] {
        let mut fixture = Fixture::new(raw);
        if shared {
            let old = fixture.doc.get_page_contents(fixture.ids[0])[0];
            fixture.page(b"");
            fixture
                .doc
                .get_dictionary_mut(fixture.ids[1])
                .unwrap()
                .set("Contents", old);
        }
        let result = single(&fixture.bytes(), OLD, None);
        assert_eq!(result.report.edits[0].bytes_removed, !shared);
        assert_eq!(
            list_images(&result.output, &opts()).unwrap().len(),
            usize::from(shared)
        );
    }
}
#[cfg(feature = "serde")]
#[test]
fn report_and_inputs_serialize_with_stable_schema() {
    let edit = request(0, OLD, Some(TARGET));
    let json = serde_json::to_value(&edit).unwrap();
    assert_eq!(serde_json::from_value::<ImageEdit>(json).unwrap(), edit);
    let result = single(&Fixture::new(DRAW).bytes(), OLD, Some(TARGET));
    let report = serde_json::to_value(result.report).unwrap();
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["edits"][0]["status"], "applied");
    assert_eq!(report["edits"][0]["bytes_removed"], false);
}

#[test]
fn filtered_inline_image_is_moved_without_changing_encoded_bytes() {
    use std::io::Write;
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(b"x EI y").unwrap();
    let compressed = encoder.finish().unwrap();
    for (filter, encoded) in [
        ("Fl", compressed),
        ("AHx", b"782045492079>".to_vec()),
        ("A85", b"BOu!rDZ~>".to_vec()),
    ] {
        let mut raw =
            format!("q 100 0 0 50 10 20 cm BI /W 6 /H 1 /BPC 8 /CS /G /F /{filter} ID\r\n")
                .into_bytes();
        raw.extend_from_slice(&encoded);
        raw.extend_from_slice(b"\nEI Q");
        let input = Fixture::new(&raw).bytes();
        let result = single(&input, OLD, Some(TARGET));
        assert_eq!(result.report.edits[0].status, Status::Applied);
        rect_eq(
            list_images(&result.output, &opts()).unwrap()[0].rect,
            TARGET,
        );
        assert!(content(&result.output, 1)
            .windows(encoded.len())
            .any(|w| w == encoded));
    }
}
#[test]
fn malformed_contents_array_is_not_silently_ignored() {
    let mut fixture = Fixture::new(DRAW);
    let stream = fixture.doc.get_page_contents(fixture.ids[0])[0];
    fixture.doc.get_dictionary_mut(fixture.ids[0]).unwrap().set(
        "Contents",
        vec![Object::Reference(stream), Object::Integer(7)],
    );
    let input = fixture.bytes();
    assert!(list_images(&input, &opts()).unwrap().is_empty());
    let result = single(&input, OLD, None);
    assert_eq!(result.report.edits[0].status, Status::SkippedContent);
    assert_eq!(result.output, input);
}
#[test]
fn unreadable_other_page_prevents_claiming_image_bytes_removed() {
    let mut fixture = Fixture::new(DRAW);
    fixture.page(b"q /Im0 Do (unterminated");
    let result = single(&fixture.bytes(), OLD, None);
    assert_eq!(result.report.edits[0].status, Status::Applied);
    assert!(!result.report.edits[0].bytes_removed);
    assert!(Document::load_mem(&result.output)
        .unwrap()
        .objects
        .contains_key(&fixture.image));
}
#[test]
fn non_resource_reference_keeps_image_bytes() {
    let mut fixture = Fixture::new(DRAW);
    fixture
        .doc
        .catalog_mut()
        .unwrap()
        .set("PrivateImageReference", fixture.image);
    let result = single(&fixture.bytes(), OLD, None);
    assert!(!result.report.edits[0].bytes_removed);
    assert!(Document::load_mem(&result.output)
        .unwrap()
        .objects
        .contains_key(&fixture.image));
}
#[test]
fn empty_edits_preserve_input_and_report_signature() {
    let mut fixture = Fixture::new(DRAW);
    fixture
        .doc
        .catalog_mut()
        .unwrap()
        .set("Perms", dictionary! {});
    let input = fixture.bytes();
    let result = edit_images(&input, &[], &opts()).unwrap();
    assert!(!result.report.modified);
    assert_eq!(result.output, input);
    assert!(result.report.signature.perms);
}

#[test]
fn dct_inline_boundary_ignores_eoi_inside_app_segment() {
    // Estructura JPEG mínima para delimitar datos (no se decodifica): un APP
    // contiene FF D9 seguido de EI; el EOI real llega después de SOS.
    let jpeg = [
        255, 216, 255, 225, 0, 9, 255, 217, b' ', b'E', b'I', b' ', 0, 255, 218, 0, 2, 1, 255, 0,
        2, 255, 217,
    ];
    let mut raw = b"q 100 0 0 50 10 20 cm BI /W 1 /H 1 /BPC 8 /CS /G /F /DCT ID ".to_vec();
    raw.extend_from_slice(&jpeg);
    raw.extend_from_slice(b" EI Q");
    let input = Fixture::new(&raw).bytes();
    let result = single(&input, OLD, Some(TARGET));
    assert_eq!(result.report.edits[0].status, Status::Applied);
    rect_eq(
        list_images(&result.output, &opts()).unwrap()[0].rect,
        TARGET,
    );
    assert!(content(&result.output, 1)
        .windows(jpeg.len())
        .any(|w| w == jpeg));
}
#[test]
fn nested_type3_surface_prevents_unverified_byte_removal() {
    let mut fixture = Fixture::new(DRAW);
    let mut resources = fixture.resources();
    resources.set(
        "Font",
        dictionary! {"F3"=>dictionary! {"Subtype"=>"Type3","CharProcs"=>dictionary! {}}},
    );
    fixture
        .doc
        .get_dictionary_mut(fixture.ids[0])
        .unwrap()
        .set("Resources", resources);
    let result = single(&fixture.bytes(), OLD, None);
    assert!(!result.report.edits[0].bytes_removed);
    assert!(Document::load_mem(&result.output)
        .unwrap()
        .objects
        .contains_key(&fixture.image));
}

#[test]
fn inline_repeated_in_contents_keeps_bytes_removed_false() {
    let raw = b"q 100 0 0 50 10 20 cm BI /W 3 /H 1 /BPC 8 /CS /G ID abc EI Q";
    let mut fixture = Fixture::new(raw);
    let stream = fixture.doc.get_page_contents(fixture.ids[0])[0];
    fixture.doc.get_dictionary_mut(fixture.ids[0]).unwrap().set(
        "Contents",
        vec![Object::Reference(stream), Object::Reference(stream)],
    );
    let result = single(&fixture.bytes(), OLD, None);
    assert_eq!(result.report.edits[0].status, Status::Applied);
    assert!(!result.report.edits[0].bytes_removed);
    assert_eq!(list_images(&result.output, &opts()).unwrap().len(), 1);
}

const CLIPPED: &[u8] = b"q\nn 43 389.8898 509.2756 257 re W* n\nq\n509.2756 0 0 337.8609 43 310.6461 cm\n/Im0 Do\nQ\nQ";
const VISIBLE: Rect = Rect {
    x: 43.,
    y: 389.8898,
    width: 509.2756,
    height: 257.,
};
const SHARED_CLIP: &[u8] =
    b"q 10 20 90 40 re W n q 100 0 0 50 10 20 cm /Im0 Do Q BT (shared) Tj ET Q";

#[test]
fn clipped_image_lists_visible_box() {
    let images = list_images(&Fixture::new(CLIPPED).bytes(), &opts()).unwrap();
    assert_eq!(images.len(), 1);
    rect_eq(images[0].rect, VISIBLE);
}

#[test]
fn clipped_image_moves_with_its_clip() {
    let target = Rect {
        x: VISIBLE.x + 10.,
        y: VISIBLE.y - 20.,
        ..VISIBLE
    };
    let result = single(&Fixture::new(CLIPPED).bytes(), VISIBLE, Some(target));
    assert_eq!(result.report.edits[0].status, Status::Applied);
    let images = list_images(&result.output, &opts()).unwrap();
    assert_eq!(images.len(), 1);
    rect_eq(images[0].rect, target);
    let raw = content(&result.output, 1);
    let ops = lopdf::content::Content::decode(&raw).unwrap().operations;
    let original = lopdf::content::Content::decode(CLIPPED).unwrap().operations;
    assert_eq!(ops.len(), original.len() + 1);
    assert_eq!(ops[0].operator, "q");
    assert_eq!(ops[1].operator, "cm");
    // Conserva literalmente el clip y la invocación; no añade otro q/Q.
    assert!(raw.ends_with(&CLIPPED[1..]));
}

#[test]
fn clipped_image_resizes_with_its_clip() {
    let target = Rect {
        x: 17.,
        y: 90.,
        width: VISIBLE.width * 0.5,
        height: VISIBLE.height * 1.75,
    };
    let result = single(&Fixture::new(CLIPPED).bytes(), VISIBLE, Some(target));
    assert_eq!(result.report.edits[0].status, Status::Applied);
    rect_eq(
        list_images(&result.output, &opts()).unwrap()[0].rect,
        target,
    );
    // Una segunda edición vuelve a usar la caja visible ya transformada.
    let again = single(&result.output, target, Some(VISIBLE));
    assert_eq!(again.report.edits[0].status, Status::Applied);
    rect_eq(
        list_images(&again.output, &opts()).unwrap()[0].rect,
        VISIBLE,
    );
}

#[test]
fn cropping_clip_shared_with_text_is_not_listed() {
    assert!(list_images(&Fixture::new(SHARED_CLIP).bytes(), &opts())
        .unwrap()
        .is_empty());
}

#[test]
fn edit_on_it_is_skipped_clipped() {
    let input = Fixture::new(SHARED_CLIP).bytes();
    for target in [Some(TARGET), None] {
        let result = single(&input, OLD, target);
        assert_eq!(result.report.edits[0].status, Status::SkippedClipped);
        assert_eq!(result.report.edits[0].status.as_str(), "skipped_clipped");
        assert!(!result.report.modified);
        assert!(!result.report.edits[0].bytes_removed);
        assert_eq!(result.output, input);
    }
    #[cfg(feature = "serde")]
    assert_eq!(
        serde_json::to_value(Status::SkippedClipped).unwrap(),
        "skipped_clipped"
    );
}

#[test]
fn unclipped_image_behaviour_unchanged() {
    let input = Fixture::new(DRAW).bytes();
    rect_eq(list_images(&input, &opts()).unwrap()[0].rect, OLD);
    let result = single(&input, OLD, Some(TARGET));
    assert_eq!(result.report.edits[0].status, Status::Applied);
    rect_eq(
        list_images(&result.output, &opts()).unwrap()[0].rect,
        TARGET,
    );
    let deleted = single(&input, OLD, None);
    assert_eq!(deleted.report.edits[0].status, Status::Applied);
    assert!(deleted.report.edits[0].bytes_removed);
    assert!(list_images(&deleted.output, &opts()).unwrap().is_empty());
}

#[test]
fn clip_with_non_identity_ctm_moves_and_resizes() {
    // La primera variante reproduce el caso del encargo; en la segunda el
    // q elegido hereda una CTM que exige conjugar la transformación.
    for raw in [
        b"q 2 0 0 2 0 0 cm 10 10 50 50 re W n q 100 0 0 100 0 0 cm /Im0 Do Q Q".as_slice(),
        b"q 2 0 0 2 13 -7 cm 0 0 m 1 1 l S q 10 10 50 50 re W n q 100 0 0 100 0 0 cm /Im0 Do Q Q Q",
        b"q 2 0.5 -0.25 3 13 -7 cm 0 0 m 1 1 l S q 10 10 50 50 re W n q 100 0 0 100 0 0 cm /Im0 Do Q Q Q",
    ] {
        let input = Fixture::new(raw).bytes();
        let old = list_images(&input, &opts()).unwrap()[0].rect;
        if raw == b"q 2 0 0 2 0 0 cm 10 10 50 50 re W n q 100 0 0 100 0 0 cm /Im0 Do Q Q" {
            rect_eq(old, Rect { x: 20., y: 20., width: 100., height: 100. });
        }
        let target = Rect { x: old.x + 10., y: old.y - 20., width: old.width * 0.7, height: old.height * 1.3 };
        let result = single(&input, old, Some(target));
        assert_eq!(result.report.edits[0].status, Status::Applied);
        rect_eq(list_images(&result.output, &opts()).unwrap()[0].rect, target);
    }
}

#[test]
fn clipped_image_checks_visible_expected_and_deletes_only_invocation() {
    let input = Fixture::new(CLIPPED).bytes();
    let full = Rect {
        x: 43.,
        y: 310.6461,
        width: 509.2756,
        height: 337.8609,
    };
    assert_eq!(
        single(&input, full, Some(TARGET)).report.edits[0].status,
        Status::SkippedStaleSelection
    );
    let deleted = single(&input, VISIBLE, None);
    assert_eq!(deleted.report.edits[0].status, Status::Applied);
    assert!(deleted.report.edits[0].bytes_removed);
    let start = CLIPPED.windows(7).position(|w| w == b"/Im0 Do").unwrap();
    let expected = [&CLIPPED[..start], b"\n", &CLIPPED[start + 7..]].concat();
    assert_eq!(content(&deleted.output, 1), expected);
}

#[test]
fn nested_clips_use_outermost_clean_group_and_intersection() {
    let raw = b"q 1 0 0 1 5 8 cm q 0 0 100 100 re W n q 10 20 50 30 re W* n q 100 0 0 100 0 0 cm /Im0 Do Q Q Q Q";
    let input = Fixture::new(raw).bytes();
    let visible = Rect {
        x: 15.,
        y: 28.,
        width: 50.,
        height: 30.,
    };
    rect_eq(list_images(&input, &opts()).unwrap()[0].rect, visible);
    let result = single(&input, visible, Some(TARGET));
    rect_eq(
        list_images(&result.output, &opts()).unwrap()[0].rect,
        TARGET,
    );
    let ops = lopdf::content::Content::decode(&content(&result.output, 1))
        .unwrap()
        .operations;
    assert_eq!(ops[1].operator, "cm");
    assert_eq!(ops[1].operands[4].as_float().unwrap(), 40.);
    assert_eq!(ops[2].operands[4].as_float().unwrap(), 5.);
}

#[test]
fn every_other_paint_operator_prevents_moving_a_shared_clip() {
    for paint in [
        "0 0 m 1 1 l S",
        "0 0 m 1 1 l s",
        "0 0 1 1 re f",
        "0 0 1 1 re F",
        "0 0 1 1 re f*",
        "0 0 1 1 re B",
        "0 0 1 1 re B*",
        "0 0 1 1 re b",
        "0 0 1 1 re b*",
        "/Sh0 sh",
        "/Im0 Do",
        "BI /W 1 /H 1 /BPC 8 /CS /G ID x EI",
        "BT (text) Tj ET",
        "BT [(text)] TJ ET",
        "BT (text) ' ET",
        "BT 0 0 (text) \" ET",
    ] {
        for before in [true, false] {
            let draw = "q 100 0 0 50 10 20 cm /Im0 Do Q";
            let raw = if before {
                format!("q 10 20 90 40 re W n q {paint} Q {draw} Q")
            } else {
                format!("q 10 20 90 40 re W n {draw} q {paint} Q Q")
            };
            let input = Fixture::new(raw.as_bytes()).bytes();
            assert!(list_images(&input, &opts()).unwrap().is_empty(), "{raw}");
            assert_eq!(
                single(&input, OLD, Some(TARGET)).report.edits[0].status,
                Status::SkippedClipped,
                "{raw}"
            );
        }
    }
}

#[test]
fn hidden_and_shared_clips_keep_original_image_indices_and_restore_state() {
    let raw = [SHARED_CLIP, b" q 500 500 10 10 re W n ", DRAW, b" Q ", DRAW].concat();
    let input = Fixture::new(&raw).bytes();
    let images = list_images(&input, &opts()).unwrap();
    assert_eq!(images.len(), 1);
    assert_eq!(images[0].index, 2);
    rect_eq(images[0].rect, OLD);
    assert_eq!(
        edit_images(&input, &[request(1, OLD, Some(TARGET))], &opts())
            .unwrap()
            .report
            .edits[0]
            .status,
        Status::SkippedClipped
    );
    let result = edit_images(&input, &[request(2, OLD, Some(TARGET))], &opts()).unwrap();
    rect_eq(
        list_images(&result.output, &opts()).unwrap()[0].rect,
        TARGET,
    );
    // Un clip que recorta en la raíz no puede trasladarse desde un q interior.
    let root = Fixture::new(&[b"10 20 90 40 re W n ".as_slice(), DRAW].concat()).bytes();
    assert!(list_images(&root, &opts()).unwrap().is_empty());
    assert_eq!(
        single(&root, OLD, Some(TARGET)).report.edits[0].status,
        Status::SkippedClipped
    );
}

#[test]
fn clipped_inline_image_moves_without_changing_its_bytes() {
    let raw =
        b"q 20 30 40 20 re W n q 100 0 0 50 10 20 cm BI /W 3 /H 1 /BPC 8 /CS /G ID abc EI Q Q";
    let input = Fixture::new(raw).bytes();
    let visible = Rect {
        x: 20.,
        y: 30.,
        width: 40.,
        height: 20.,
    };
    let images = list_images(&input, &opts()).unwrap();
    assert!(images[0].inline);
    rect_eq(images[0].rect, visible);
    let result = single(&input, visible, Some(TARGET));
    rect_eq(
        list_images(&result.output, &opts()).unwrap()[0].rect,
        TARGET,
    );
    assert!(content(&result.output, 1)
        .windows(7)
        .any(|w| w == b"abc EI "));
}

#[test]
fn curved_clip_uses_curve_extrema_and_closed_paths() {
    // El punto más alto de esta Bézier está en y=75, no en los controles y=100.
    for path in [
        "0 0 m 0 100 100 100 100 0 c h",
        "0 0 m 0 0 100 100 100 0 c 100 0 l 0 0 l h",
        "0 0 m 100 100 100 0 v h",
        "0 0 m 0 100 100 0 y h",
    ] {
        let raw = format!("q {path} W n q 100 0 0 100 0 0 cm /Im0 Do Q Q");
        let input = Fixture::new(raw.as_bytes()).bytes();
        let old = list_images(&input, &opts()).unwrap()[0].rect;
        if path == "0 0 m 0 100 100 100 100 0 c h" {
            rect_eq(
                old,
                Rect {
                    x: 0.,
                    y: 0.,
                    width: 100.,
                    height: 75.,
                },
            );
        }
        let result = single(&input, old, Some(TARGET));
        rect_eq(
            list_images(&result.output, &opts()).unwrap()[0].rect,
            TARGET,
        );
    }
}
