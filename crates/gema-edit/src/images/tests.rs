use super::*;
use crate::test_support::Fixture;

#[test]
fn skia_shared_page_clip_does_not_hide_flipped_image() {
    let mut fixture = Fixture::new();
    let image = fixture.content_stream(
        dictionary! {"Type"=>"XObject", "Subtype"=>"Image", "Width"=>1,
        "Height"=>1, "BitsPerComponent"=>8, "ColorSpace"=>"DeviceGray"},
        &[128],
    );
    let raw = b"q 0 0 300 300 re W* n 1 1 2 2 re f /Span <</MCID 0>> BDC
        q 100 0 0 -50 10 70 cm EMC /Figure <</MCID 1>> BDC /Im0 Do Q EMC Q";
    let contents = fixture.content_stream(dictionary! {}, raw);
    fixture.add_page(
        contents,
        Some(dictionary! {"XObject"=>dictionary! {"Im0"=>image}}),
        vec![],
    );
    let opts = EditOptions::default();
    let images = list_images(&fixture.bytes(), &opts).unwrap();
    assert_eq!(images.len(), 1);
    assert_eq!(
        images[0].rect,
        Rect {
            x: 10.,
            y: 20.,
            width: 100.,
            height: 50.
        }
    );
}
