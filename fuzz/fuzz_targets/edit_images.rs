#![no_main]
use gema_edit::{edit_images, list_images, EditOptions, ImageEdit, ObjectBudget, Rect};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let byte = |i| data.get(i).copied().unwrap_or(0);
    let opts = EditOptions {
        max_input_bytes: 4 * 1024 * 1024,
        max_decompressed_bytes: 1024 * 1024,
        max_content_operations: 16_384,
        budget: ObjectBudget {
            max_total_decompressed_bytes: 4 * 1024 * 1024,
            max_streams: 256,
            max_inspected_objects: 4096,
            ..Default::default()
        },
        ..Default::default()
    };
    let target = Rect {
        x: f64::from(byte(0)),
        y: f64::from(byte(1)),
        width: f64::from(byte(2)),
        height: f64::from(byte(3)),
    };
    let mut edits = vec![ImageEdit {
        page: u32::from(byte(4)),
        index: u32::from(byte(5)),
        expected: target,
        target: Some(target),
    }];
    if let Ok(images) = list_images(data, &opts) {
        for (i, image) in images.into_iter().take(16).enumerate() {
            edits.push(ImageEdit {
                page: image.page,
                index: image.index,
                expected: if byte(6) % 3 == 0 { target } else { image.rect },
                target: if (i + usize::from(byte(7))) % 2 == 0 {
                    None
                } else {
                    Some(target)
                },
            });
        }
    }
    if let Ok(result) = edit_images(data, &edits, &opts) {
        let _ = list_images(&result.output, &opts);
    }
});
