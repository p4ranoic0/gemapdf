use gema_edit::{decrypt, encrypt, EditError, EditOptions};
use lopdf::{dictionary, Document, LoadOptions, Object, Stream, StringFormat};

const SECRETS: [&[u8]; 6] = [
    b"Expediente reservado",
    b"texto de la pagina",
    b"paleta secreta",
    b"certificado del firmante",
    b"imagen de la firma",
    b"marca del productor",
];

/// Página con un string dentro del diccionario de un stream, una firma visible
/// y un trailer con `/Info` directo, un string suelto y sin `/ID`.
fn document() -> Document {
    let text = |s: &[u8]| Object::String(s.to_vec(), StringFormat::Literal);
    let mut doc = Document::with_version("1.4");
    let pages = doc.new_object_id();
    let content = doc.add_object(Stream::new(
        dictionary! { "Marca" => dictionary! { "K" => vec![text(SECRETS[2])] } },
        SECRETS[1].to_vec(),
    ));
    let look = doc.add_object(Stream::new(
        dictionary! { "Type" => "XObject", "Subtype" => "Form" },
        SECRETS[4].to_vec(),
    ));
    let signature = doc.add_object(dictionary! {
        "Type" => "Sig", "Filter" => "Adobe.PPKLite", "Contents" => text(SECRETS[3]),
        "ByteRange" => vec![0.into(), 10.into(), 20.into(), 10.into()],
    });
    let field = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Widget", "FT" => "Sig", "V" => signature,
        "Rect" => vec![0.into(), 0.into(), 50.into(), 50.into()],
        "AP" => dictionary! { "N" => look },
    });
    let page = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages, "Contents" => content,
        "MediaBox" => vec![0.into(), 0.into(), 100.into(), 100.into()],
        "Annots" => vec![field.into()],
    });
    doc.objects.insert(
        pages,
        dictionary! { "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1 }.into(),
    );
    let root = doc.add_object(dictionary! {
        "Type" => "Catalog", "Pages" => pages,
        "AcroForm" => dictionary! { "Fields" => vec![field.into()], "SigFlags" => 3 },
    });
    doc.trailer.set("Root", root);
    doc.trailer
        .set("Info", dictionary! { "Title" => text(SECRETS[0]) });
    doc.trailer.set("Productor", text(SECRETS[5]));
    doc
}

fn bytes(mut doc: Document, modern: bool) -> Vec<u8> {
    let mut out = Vec::new();
    if modern {
        doc.save_modern(&mut out).unwrap();
    } else {
        doc.save_to(&mut out).unwrap();
    }
    out
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

fn seal(input: &[u8], password: &str) -> Result<Vec<u8>, EditError> {
    encrypt(input, password, &EditOptions::default())
}

fn open(input: &[u8], password: &str) -> Result<Vec<u8>, EditError> {
    decrypt(input, password, &EditOptions::default())
}

#[test]
fn nothing_readable_is_left_and_everything_comes_back() {
    for modern in [false, true] {
        let input = bytes(document(), modern);
        let output = seal(&input, "clave").unwrap();
        for secret in SECRETS {
            assert!(!contains(&output, secret), "{}", secret.escape_ascii());
        }
        let plain = Document::load_mem(&open(&output, "clave").unwrap()).unwrap();
        let all: String = plain.objects.values().map(|o| format!("{o:?}")).collect();
        let streams: Vec<_> = plain
            .objects
            .values()
            .filter_map(|o| o.as_stream().ok())
            .collect();
        for secret in &SECRETS[..5] {
            let as_text = format!("{:?}", Object::string_literal(*secret));
            assert!(
                all.contains(&as_text) || streams.iter().any(|s| s.content == *secret),
                "{}",
                secret.escape_ascii()
            );
        }
        assert_eq!(plain.get_pages().len(), 1);
    }
}

#[test]
fn encryption_dictionary_is_readable_by_other_tools() {
    let output = seal(&bytes(document(), true), "clave").unwrap();
    let doc = Document::load_mem(&output).unwrap();
    let dict = doc.get_encrypted().unwrap();
    let filter = dict.get(b"CF").and_then(Object::as_dict).unwrap();
    let filter = filter.get(b"StdCF").and_then(Object::as_dict).unwrap();
    let int = |d: &lopdf::Dictionary, key: &[u8]| d.get(key).unwrap().as_i64().unwrap();
    assert_eq!((int(dict, b"V"), int(dict, b"R")), (5, 6));
    // Sin estos /Length poppler descifra basura.
    assert_eq!((int(dict, b"Length"), int(filter, b"Length")), (256, 32));
    // -4: todos los permisos.
    assert_eq!(int(dict, b"P"), -4);
    assert_eq!(doc.version, "2.0");
    let id = doc.trailer.get(b"ID").unwrap().as_array().unwrap();
    assert!(id.iter().all(|s| s.as_str().unwrap().len() == 16));
    // Un string cifrado dentro de un ObjStm también cifrado saldría ilegible.
    assert!(!contains(&output, b"/ObjStm"));
}

#[test]
fn only_the_password_opens_it_and_every_run_differs() {
    let input = bytes(document(), false);
    let output = seal(&input, "clave").unwrap();
    for wrong in ["", "Clave", "clave "] {
        assert!(matches!(
            open(&output, wrong),
            Err(EditError::WrongPassword)
        ));
    }
    let doc = Document::load_mem(&output).unwrap();
    assert!(doc.authenticate_user_password("clave").is_ok());
    assert!(doc.authenticate_owner_password("clave").is_err());
    assert!(doc.authenticate_owner_password("").is_err());
    let key = |pdf: &[u8]| {
        let doc = Document::load_mem_with_options(pdf, LoadOptions::with_password("clave"));
        doc.unwrap()
            .encryption_state
            .unwrap()
            .file_encryption_key()
            .to_vec()
    };
    assert_ne!(key(&output), key(&seal(&input, "clave").unwrap()));
}

#[test]
fn passwords_work_however_they_are_typed_or_are_rejected() {
    let input = bytes(document(), false);
    let (composed, decomposed) = ("a\u{f1}o t\u{fa}", "an\u{303}o tu\u{301}");
    for password in [composed, decomposed] {
        let output = seal(&input, password).unwrap();
        // Los lectores que no normalizan reciben la forma compuesta.
        let doc = Document::load_mem(&output).unwrap();
        assert!(doc.authenticate_raw_user_password(composed).is_ok());
        assert!(open(&output, composed).is_ok());
        assert!(open(&output, decomposed).is_ok());
    }
    assert!(open(&seal(&input, &"ñ".repeat(63)).unwrap(), &"ñ".repeat(63)).is_ok());
    assert!(seal(&input, &"a".repeat(127)).is_ok());
    let long = ["a".repeat(128), "ñ".repeat(64)];
    let ambiguous = ["1º", "a\u{a0}b", "a\u{ad}b", "\u{ad}", "clave 🔒", "a\tb"];
    for password in long.iter().map(String::as_str).chain(ambiguous).chain([""]) {
        assert!(
            matches!(seal(&input, password), Err(EditError::InvalidPassword(_))),
            "{password:?}"
        );
    }
}

#[test]
fn encrypted_oversized_and_broken_inputs_are_errors() {
    let input = bytes(document(), false);
    let output = seal(&input, "clave").unwrap();
    assert!(matches!(seal(&output, "otra"), Err(EditError::Encrypted)));
    let small = EditOptions {
        max_input_bytes: input.len() - 1,
        ..EditOptions::default()
    };
    assert!(matches!(
        encrypt(&input, "a", &small),
        Err(EditError::LimitExceeded(_))
    ));
    assert!(seal(b"no es un pdf", "a").is_err());

    // Con un filtro /Crypt propio, el stream quedaría en claro sin avisar.
    let mut doc = document();
    let page = *doc.get_pages().values().next().unwrap();
    let content = doc.get_page_contents(page)[0];
    let stream = doc.get_object_mut(content).unwrap().as_stream_mut();
    let stream = stream.unwrap();
    stream.dict.set("Filter", "Crypt");
    stream.dict.set("DecodeParms", dictionary! {});
    assert!(matches!(
        seal(&bytes(doc, false), "a"),
        Err(EditError::Parse(_))
    ));
}
