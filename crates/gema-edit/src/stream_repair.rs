//! Streams con `/Length` erróneo.
//!
//! lopdf 0.43 los convierte en un diccionario vacío de contenido sin dar error:
//! al guardar, la página salía en blanco o la firma dejaba de verse. Los demás
//! lectores buscan `endstream`; aquí se hace lo mismo. (Gemelo en `gema-edit` y
//! `gema-compress`, que no comparten crate.)

use lopdf::encryption::decrypt_object;
use lopdf::xref::XrefEntry;
use lopdf::{Document, Object, ObjectId, ObjectStream, Stream};

/// Un diccionario mayor que esto no lleva stream: acota la búsqueda por objeto.
const MAX_DICT: usize = 64 * 1024;

/// Recupera los streams que lopdf perdió. `false` si alguno no se pudo leer:
/// seguir entregaría el documento sin ese contenido.
#[must_use]
pub(crate) fn repair_streams(doc: &mut Document, input: &[u8]) -> bool {
    let mut offsets: Vec<usize> = doc
        .reference_table
        .entries
        .values()
        .filter_map(normal_offset)
        .collect();
    offsets.sort_unstable();
    let mut repaired: Vec<(ObjectId, Vec<u8>)> = Vec::new();
    let mut complete = true;
    for (&id, object) in &doc.objects {
        let current = match object {
            Object::Dictionary(_) => None,
            // Con `/Length` indirecto lopdf copia los bytes sin buscar `endstream`.
            Object::Stream(stream) if stream.start_position.is_some() => Some(&stream.content),
            _ => continue,
        };
        let Some(offset) = doc.reference_table.get(id.0).and_then(normal_offset) else {
            continue;
        };
        let Some(start) = stream_start(input, offset, id) else {
            continue;
        };
        if current.is_some_and(|content| {
            input
                .get(start + content.len()..)
                .is_some_and(|rest| skip_space(rest).starts_with(b"endstream"))
        }) {
            continue;
        }
        // El contenido no pasa del objeto siguiente: también acota el trabajo.
        let next = offsets.partition_point(|&other| other <= offset);
        let limit = offsets
            .get(next)
            .map_or(input.len(), |&o| o.min(input.len()));
        match input.get(start..limit).and_then(stream_data) {
            Some(data) => repaired.push((id, data.to_vec())),
            None => complete = false,
        }
    }
    let state = doc.encryption_state.clone();
    for (id, data) in repaired {
        let dict = match doc.objects.get_mut(&id) {
            Some(Object::Dictionary(dict)) => std::mem::take(dict),
            Some(Object::Stream(stream)) => std::mem::take(&mut stream.dict),
            _ => continue,
        };
        let mut object = Object::Stream(Stream::new(dict, data));
        if let Some(state) = &state {
            complete &= decrypt_object(state, id, &mut object).is_ok();
        }
        if let Object::Stream(stream) = &mut object {
            // Los objetos que llevaba dentro tampoco se cargaron.
            if stream.dict.has_type(b"ObjStm") {
                match ObjectStream::new(stream) {
                    Ok(inner) => {
                        for (id, object) in inner.objects {
                            doc.objects.entry(id).or_insert(object);
                        }
                    }
                    Err(_) => complete = false,
                }
            }
        }
        doc.objects.insert(id, object);
    }
    complete
}

fn normal_offset(entry: &XrefEntry) -> Option<usize> {
    match entry {
        XrefEntry::Normal { offset, .. } => Some(*offset as usize),
        _ => None,
    }
}

fn skip_space(bytes: &[u8]) -> &[u8] {
    let blank = |b: &u8| matches!(b, 0 | 9 | 10 | 12 | 13 | 32);
    &bytes[bytes.iter().take_while(|b| blank(b)).count()..]
}

fn find(bytes: &[u8], needle: &[u8]) -> Option<usize> {
    bytes.windows(needle.len()).position(|w| w == needle)
}

/// Dónde empiezan los datos del objeto `id`, o `None` si no es un stream.
fn stream_start(input: &[u8], offset: usize, id: ObjectId) -> Option<usize> {
    let body = skip_space(input.get(offset..)?);
    let head = format!("{} {}", id.0, id.1);
    let body = skip_space(body.strip_prefix(head.as_bytes())?).strip_prefix(b"obj")?;
    let window = &body[..body.len().min(MAX_DICT)];
    let window = &window[..find(window, b"endobj").unwrap_or(window.len())];
    let mut from = 0;
    while let Some(at) = find(&window[from..], b"stream").map(|at| at + from) {
        if window[..at].trim_ascii_end().ends_with(b">>") {
            let after = &body[at + 6..];
            let after = &after[after.iter().take_while(|b| matches!(b, 9 | 32)).count()..];
            let data = after
                .strip_prefix(b"\r\n")
                .or_else(|| after.strip_prefix(b"\n"))
                .or_else(|| after.strip_prefix(b"\r"))
                .unwrap_or(after);
            return Some(input.len() - data.len());
        }
        from = at + 6;
    }
    None
}

/// Los datos hasta su `endstream`, sin el salto de línea que lo precede.
fn stream_data(bytes: &[u8]) -> Option<&[u8]> {
    let mut from = 0;
    let mut first = None;
    let end = loop {
        let Some(at) = find(&bytes[from..], b"endstream").map(|at| at + from) else {
            break first?;
        };
        if skip_space(&bytes[at + 9..]).starts_with(b"endobj") {
            break at;
        }
        first.get_or_insert(at);
        from = at + 9;
    };
    let data = &bytes[..end];
    Some(
        data.strip_suffix(b"\r\n")
            .or_else(|| data.strip_suffix(b"\n"))
            .or_else(|| data.strip_suffix(b"\r"))
            .unwrap_or(data),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pdf(length: &str, extra: &str) -> Vec<u8> {
        let objects = [
            "<</Type/Catalog/Pages 2 0 R>>".to_string(),
            "<</Type/Pages/Kids[3 0 R]/Count 1>>".into(),
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 9 9]/Contents 4 0 R/T(no es stream)>>".into(),
            format!("<</Length {length}>>\nstream\n0 0 5 5 re f\n{extra}"),
            "12".into(),
            "99".into(),
        ];
        let mut out = b"%PDF-1.4\n".to_vec();
        let mut table = String::from("xref\n0 7\n0000000000 65535 f \n");
        for (i, body) in objects.iter().enumerate() {
            table += &format!("{:010} 00000 n \n", out.len());
            out.extend(format!("{} 0 obj\n{body}\nendobj\n", i + 1).bytes());
        }
        let start = out.len();
        out.extend(
            format!("{table}trailer\n<</Size 7/Root 1 0 R>>\nstartxref\n{start}\n%%EOF").bytes(),
        );
        out
    }

    #[test]
    fn a_wrong_length_never_loses_the_content() {
        for length in [
            "12", "9", "11", "14", "15", "500", "99999", "5 0 R", "6 0 R", "8 0 R",
        ] {
            let input = pdf(length, "endstream");
            let mut doc = Document::load_mem(&input).unwrap();
            assert!(repair_streams(&mut doc, &input), "{length}");
            let stream = doc.objects[&(4, 0)].as_stream().unwrap();
            assert_eq!(stream.content, b"0 0 5 5 re f", "{length}");
            assert!(doc.objects[&(3, 0)].as_dict().is_ok());
        }
    }

    #[test]
    fn a_stream_without_end_is_reported() {
        let input = pdf("500", "");
        let mut doc = Document::load_mem(&input).unwrap();
        assert!(!repair_streams(&mut doc, &input));
    }
}
