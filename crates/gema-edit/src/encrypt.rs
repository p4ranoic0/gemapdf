//! Cifrado de documentos con contraseña.

use std::collections::BTreeMap;
use std::sync::Arc;

use lopdf::encryption::crypt_filters::{Aes256CryptFilter, CryptFilter};
use lopdf::encryption::encrypt_object;
use lopdf::{
    Dictionary, Document, EncryptionState, EncryptionVersion, Object, Permissions, StringFormat,
};
use unicode_normalization::UnicodeNormalization;

use crate::{EditError, EditOptions, LimitKind};

/// Devuelve `input` cifrado con AES-256 (revisión 6, PDF 2.0).
///
/// `password` es la contraseña de apertura; no hay restricciones de uso y la del
/// propietario es aleatoria y se descarta: sin `password` no hay forma de abrirlo.
/// Falla con [`EditError::Encrypted`] si el documento ya estaba cifrado, aunque
/// sólo tuviera permisos, y con [`EditError::InvalidPassword`] si la contraseña
/// está vacía, pasa de 127 bytes UTF-8 o tiene caracteres que cada lector
/// interpreta distinto (`º`, emojis). La ñ y las tildes sirven, compuestas o no,
/// pero PDFKit (macOS, iOS) no abre ningún PDF con contraseña no ASCII.
///
/// Reescribe el archivo: una firma digital deja de ser válida, aunque su imagen
/// visible se conserva, y las revisiones anteriores desaparecen. Como en todo PDF
/// cifrado, quedan legibles la estructura y los nombres (`/Name`), no los textos.
/// Sólo aplica `opts.max_input_bytes`.
pub fn encrypt(input: &[u8], password: &str, opts: &EditOptions) -> Result<Vec<u8>, EditError> {
    if input.len() > opts.max_input_bytes {
        return Err(EditError::LimitExceeded(LimitKind::InputBytes));
    }
    let password = portable_password(password)?;
    let parse = |e: lopdf::Error| EditError::Parse(e.to_string());
    let mut doc = crate::decrypt::load(input)?;
    if doc.trailer.has(b"Encrypt") || doc.was_encrypted() {
        return Err(EditError::Encrypted);
    }
    if doc.get_pages().is_empty() {
        return Err(EditError::Parse("the document has no pages".into()));
    }
    clean_trailer(&mut doc)?;
    // Sin revisiones viejas, xref ni ObjStm ya desplegados.
    doc.prune_objects();

    let owner: String = random::<32>()?.iter().map(|b| format!("{b:02x}")).collect();
    let filter: Arc<dyn CryptFilter> = Arc::new(Aes256CryptFilter);
    let state = EncryptionState::try_from(EncryptionVersion::V5 {
        encrypt_metadata: true,
        crypt_filters: BTreeMap::from([(b"StdCF".to_vec(), filter)]),
        file_encryption_key: &random::<32>()?,
        stream_filter: b"StdCF".to_vec(),
        string_filter: b"StdCF".to_vec(),
        owner_password: &owner,
        user_password: &password,
        permissions: Permissions::all(),
    })
    .map_err(parse)?;
    for (&id, object) in &mut doc.objects {
        let Object::Stream(stream) = object else {
            continue;
        };
        // Un filtro /Crypt propio dejaría ese stream sin cifrar.
        if stream.filters().is_ok_and(|f| f.contains(&&b"Crypt"[..])) {
            return Err(EditError::Parse("unsupported /Crypt filter".into()));
        }
        // lopdf 0.43 cifra el contenido pero no los strings del diccionario.
        for (_, value) in stream.dict.iter_mut() {
            encrypt_object(&state, id, value).map_err(|e| EditError::Parse(e.to_string()))?;
        }
    }
    doc.encrypt(&state).map_err(parse)?;
    // lopdf omite /Length en AES-256: poppler descifra basura y qpdf avisa.
    let dict = doc.trailer.get(b"Encrypt").and_then(Object::as_reference);
    dict.and_then(|id| doc.get_object_mut(id))
        .and_then(Object::as_dict_mut)
        .and_then(|dict| {
            dict.set("Length", 256);
            dict.get_mut(b"CF")?.as_dict_mut()?.get_mut(b"StdCF")
        })
        .and_then(Object::as_dict_mut)
        .map_err(parse)?
        .set("Length", 32);
    if doc.version.as_str() < "2.0" {
        doc.version = "2.0".into();
    }
    let mut output = Vec::new();
    // Sin object streams: lopdf ya cifró cada string por separado, y dentro de
    // un ObjStm irían cifrados dos veces.
    doc.save_to(&mut output)
        .map_err(|e| EditError::Io(e.to_string()))?;
    Ok(output)
}

/// La contraseña en la única forma que abre en todos los lectores: Acrobat le
/// aplica SASLprep, pero qpdf, poppler y pdf.js usan los bytes tal como se
/// teclean (NFC). Donde las dos formas difieren, alguno no abriría el archivo.
fn portable_password(password: &str) -> Result<String, EditError> {
    let typed: String = password.nfc().collect();
    if typed.is_empty() {
        return Err(EditError::InvalidPassword("it is empty"));
    }
    if typed.len() > 127 {
        return Err(EditError::InvalidPassword("it is longer than 127 bytes"));
    }
    if !stringprep::saslprep(&typed).is_ok_and(|prepared| prepared == typed) {
        return Err(EditError::InvalidPassword(
            "it has characters that PDF readers interpret differently",
        ));
    }
    Ok(typed)
}

/// El trailer no se cifra: sólo quedan `/Root`, `/Info` e `/ID`, que es
/// obligatorio en un documento cifrado.
fn clean_trailer(doc: &mut Document) -> Result<(), EditError> {
    let old = std::mem::take(&mut doc.trailer);
    let mut trailer = Dictionary::new();
    for key in [&b"Root"[..], b"Info"] {
        match old.get(key) {
            Ok(Object::Reference(id)) => trailer.set(key, *id),
            Ok(Object::Dictionary(dict)) => trailer.set(key, doc.add_object(dict.clone())),
            _ => {}
        }
    }
    let id = match old.get(b"ID") {
        Ok(Object::Array(id)) if id.len() == 2 && id.iter().all(|s| s.as_str().is_ok()) => {
            id.clone()
        }
        _ => vec![Object::String(random::<16>()?.to_vec(), StringFormat::Hexadecimal); 2],
    };
    trailer.set("ID", id);
    doc.trailer = trailer;
    Ok(())
}

fn random<const N: usize>() -> Result<[u8; N], EditError> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|e| EditError::Io(e.to_string()))?;
    Ok(bytes)
}
