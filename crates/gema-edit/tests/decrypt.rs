use gema_edit::{decrypt, EditError, EditOptions};
use lopdf::encryption::crypt_filters::{Aes128CryptFilter, Aes256CryptFilter, CryptFilter};
use lopdf::encryption::encrypt_object;
use lopdf::{
    dictionary, Document, EncryptionState, EncryptionVersion, Object, Permissions, Stream,
    StringFormat,
};
use std::collections::BTreeMap;
use std::sync::Arc;

const PALETTE: &[u8] = &[1, 2, 3, 250, 251, 252];
const TITLE: &[u8] = b"Expediente reservado";

fn document() -> Document {
    let mut doc = Document::with_version("1.7");
    let pages = doc.new_object_id();
    let image = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Image", "Width" => 8, "Height" => 1,
            "BitsPerComponent" => 1,
            "ColorSpace" => vec![
                "Indexed".into(), "DeviceRGB".into(), 1.into(),
                Object::String(PALETTE.to_vec(), StringFormat::Hexadecimal),
            ],
        },
        vec![0b1010_1010],
    ));
    let content = doc.add_object(Stream::new(
        dictionary! {},
        b"q 80 0 0 10 0 0 cm /I Do Q".to_vec(),
    ));
    let page = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages, "Contents" => content,
        "MediaBox" => vec![0.into(), 0.into(), 100.into(), 100.into()],
        "Resources" => dictionary! { "XObject" => dictionary! { "I" => image } },
    });
    doc.objects.insert(
        pages,
        dictionary! { "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1 }.into(),
    );
    let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    let info = doc.add_object(dictionary! { "Title" => Object::string_literal(TITLE) });
    doc.trailer.set("Root", root);
    doc.trailer.set("Info", info);
    let id = Object::String(vec![7; 16], StringFormat::Hexadecimal);
    doc.trailer.set("ID", vec![id.clone(), id]);
    doc
}

fn bytes(mut doc: Document) -> Vec<u8> {
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

fn encrypted(kind: &str, user: &str) -> Vec<u8> {
    let mut doc = document();
    let filters = |filter: Arc<dyn CryptFilter>| BTreeMap::from([(b"StdCF".to_vec(), filter)]);
    let permissions = Permissions::empty();
    let state = match kind {
        "rc4" => EncryptionVersion::V2 {
            document: &doc,
            owner_password: "dueño",
            user_password: user,
            key_length: 128,
            permissions,
        },
        "aes128" => EncryptionVersion::V4 {
            document: &doc,
            encrypt_metadata: true,
            crypt_filters: filters(Arc::new(Aes128CryptFilter)),
            stream_filter: b"StdCF".to_vec(),
            string_filter: b"StdCF".to_vec(),
            owner_password: "dueño",
            user_password: user,
            permissions,
        },
        _ => EncryptionVersion::V5 {
            encrypt_metadata: true,
            crypt_filters: filters(Arc::new(Aes256CryptFilter)),
            file_encryption_key: &[9; 32],
            stream_filter: b"StdCF".to_vec(),
            string_filter: b"StdCF".to_vec(),
            owner_password: "dueño",
            user_password: user,
            permissions,
        },
    };
    let state = EncryptionState::try_from(state).unwrap();
    // lopdf tampoco cifra los diccionarios de los streams; un PDF conforme sí.
    for (&id, object) in &mut doc.objects {
        if let Object::Stream(stream) = object {
            for (_, value) in stream.dict.iter_mut() {
                encrypt_object(&state, id, value).unwrap();
            }
        }
    }
    doc.encrypt(&state).unwrap();
    bytes(doc)
}

fn assert_plain(output: &[u8]) {
    let doc = Document::load_mem(output).unwrap();
    assert!(!doc.is_encrypted() && !doc.was_encrypted());
    assert_eq!(doc.get_pages().len(), 1);
    let image = doc
        .objects
        .values()
        .filter_map(|o| o.as_stream().ok())
        .find(|s| s.dict.has(b"ColorSpace"))
        .unwrap();
    assert_eq!(image.get_plain_content().unwrap(), [0b1010_1010]);
    let space = image.dict.get(b"ColorSpace").unwrap().as_array().unwrap();
    assert_eq!(space[3].as_str().unwrap(), PALETTE);
    let info = doc.trailer.get(b"Info").unwrap().as_reference().unwrap();
    let title = doc.get_dictionary(info).unwrap().get(b"Title").unwrap();
    assert_eq!(title.as_str().unwrap(), TITLE);
}

#[test]
fn opens_with_either_password_and_keeps_every_string() {
    for kind in ["rc4", "aes128", "aes256"] {
        let input = encrypted(kind, "clave");
        assert_plain(&decrypt(&input, "clave", &EditOptions::default()).unwrap());
        // Una clave correcta que lopdf no sabe usar es un error, nunca basura.
        let accented = encrypted(kind, "clave ñ");
        for (input, password) in [(&input, "dueño"), (&accented, "clave ñ")] {
            match decrypt(input, password, &EditOptions::default()) {
                Ok(output) if kind == "aes256" => assert_plain(&output),
                Err(EditError::UnsupportedPassword) if kind != "aes256" => {}
                other => panic!("{kind} {password:?}: {:?}", other.map(|o| o.len())),
            }
        }
        for password in ["", "Clave", "otra"] {
            let result = decrypt(&input, password, &EditOptions::default());
            assert!(
                matches!(result, Err(EditError::WrongPassword)),
                "{kind} {password:?}"
            );
        }
    }
}

#[test]
fn permission_only_documents_open_without_a_password() {
    assert_plain(&decrypt(&encrypted("aes256", ""), "", &EditOptions::default()).unwrap());
}

#[test]
fn plain_documents_come_back_untouched() {
    let input = bytes(document());
    assert_eq!(
        decrypt(&input, "x", &EditOptions::default()).unwrap(),
        input
    );
}

#[test]
fn garbage_and_oversized_inputs_are_errors() {
    let input = encrypted("aes256", "a");
    let small = EditOptions {
        max_input_bytes: input.len() - 1,
        ..EditOptions::default()
    };
    assert!(matches!(
        decrypt(&input, "a", &small),
        Err(EditError::LimitExceeded(_))
    ));
    assert!(decrypt(b"no es un pdf", "a", &EditOptions::default()).is_err());
    for cut in (0..input.len()).step_by(97) {
        let _ = decrypt(&input[..cut], "a", &EditOptions::default());
    }
}
