//! Apertura de documentos cifrados.

use std::borrow::Cow;

use lopdf::encryption::decrypt_object;
use lopdf::{Document, LoadOptions, Object};

use crate::{EditError, EditOptions, LimitKind};

/// Devuelve `input` sin cifrar, abierto con `password`.
///
/// Sirve la contraseña de apertura; con AES-256 también la del propietario. El resultado **no** lleva contraseña ni restricciones: avisarlo es
/// tarea del llamador, igual que decidir si respeta los permisos del original.
/// Un documento sin cifrar vuelve tal cual.
///
/// Falla con [`EditError::WrongPassword`] si la contraseña no abre el archivo y
/// con [`EditError::UnsupportedPassword`] si es correcta pero no se puede usar:
/// con RC4 y AES-128, la del propietario o una de apertura con letras no ASCII.
/// Sólo aplica `opts.max_input_bytes`.
pub fn decrypt(input: &[u8], password: &str, opts: &EditOptions) -> Result<Vec<u8>, EditError> {
    if input.len() > opts.max_input_bytes {
        return Err(EditError::LimitExceeded(LimitKind::InputBytes));
    }
    let parse = |e: lopdf::Error| EditError::Parse(e.to_string());
    let mut doc = Document::load_mem(input).map_err(parse)?;
    if doc.is_encrypted() {
        let password = usable_password(&doc, password)?;
        doc = Document::load_mem_with_options(input, LoadOptions::with_password(&password))
            .map_err(parse)?;
    }
    if !doc.was_encrypted() {
        if doc.trailer.has(b"Encrypt") {
            return Err(EditError::Parse("unsupported encryption".into()));
        }
        return Ok(input.to_vec());
    }
    // lopdf calla los objetos que no pudo descifrar; sin páginas no hay documento.
    if doc.get_pages().is_empty() {
        return Err(EditError::Parse(
            "the decrypted document has no pages".into(),
        ));
    }
    complete(&mut doc, input)?;
    // Fuera la xref vieja, que aún cita /Encrypt, y los ObjStm ya desplegados.
    doc.prune_objects();
    let mut output = Vec::new();
    doc.save_modern(&mut output)
        .map_err(|e| EditError::Io(e.to_string()))?;
    Ok(output)
}

/// shortcut: hasta la revisión 4, lopdf 0.43 acepta más contraseñas de las que
/// convierte bien en clave y entrega contenido ilegible sin error. Aquí se exige
/// la que sí funciona; quitar esta comprobación cuando lopdf lo corrija.
fn usable_password<'a>(doc: &Document, password: &'a str) -> Result<Cow<'a, str>, EditError> {
    let revision = doc
        .get_encrypted()
        .and_then(|dict| dict.get(b"R"))
        .and_then(Object::as_i64)
        .map_err(|e| EditError::Parse(e.to_string()))?;
    let usable = if revision <= 4 {
        doc.authenticate_raw_user_password(password)
    } else {
        doc.authenticate_raw_password(password)
    };
    if usable.is_ok() {
        return Ok(password.into());
    }
    // lopdf normaliza al autenticar pero no al derivar la clave: una ñ en dos
    // partes (NFD) sólo abre si se le entrega ya normalizada.
    if revision > 4 {
        if let Ok(normalized) = stringprep::saslprep(password) {
            if doc.authenticate_raw_password(normalized.as_bytes()).is_ok() {
                return Ok(normalized);
            }
        }
    }
    match doc.authenticate_password(password) {
        Ok(()) => Err(EditError::UnsupportedPassword),
        Err(lopdf::Error::Decryption(lopdf::encryption::DecryptionError::IncorrectPassword))
        | Err(lopdf::Error::InvalidPassword) => Err(EditError::WrongPassword),
        Err(e) => Err(EditError::Parse(e.to_string())),
    }
}

/// `Document::load_mem` con los diccionarios de los streams ya descifrados.
pub(crate) fn load(input: &[u8]) -> Result<Document, EditError> {
    let mut doc = Document::load_mem(input).map_err(|e| EditError::Parse(e.to_string()))?;
    complete(&mut doc, input)?;
    Ok(doc)
}

/// Lo que lopdf deja a medias al cargar: diccionarios cifrados y streams perdidos.
fn complete(doc: &mut Document, input: &[u8]) -> Result<(), EditError> {
    // En este orden: el diccionario de un stream perdido ya viene descifrado.
    decrypt_stream_dicts(doc);
    if crate::stream_repair::repair_streams(doc, input) {
        Ok(())
    } else {
        Err(EditError::Parse("a stream has no readable end".into()))
    }
}

/// lopdf 0.43 descifra el contenido de los streams pero no los strings de su
/// diccionario; una paleta `/Indexed` directa saldría con colores falsos.
fn decrypt_stream_dicts(doc: &mut Document) {
    let Some(state) = doc.encryption_state.clone() else {
        return;
    };
    for (&id, object) in &mut doc.objects {
        let Object::Stream(stream) = object else {
            continue;
        };
        if stream.dict.has_type(b"XRef") {
            continue;
        }
        for (_, value) in stream.dict.iter_mut() {
            // Un string ilegible se queda como está, igual que hace lopdf.
            let _ = decrypt_object(&state, id, value);
        }
    }
}
