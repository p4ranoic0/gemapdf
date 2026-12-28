//! Lectura acotada de streams.
//!
//! `lopdf::Stream::decompressed_content` descomprime sin tope y
//! `Document::get_page_content` devuelve bytes crudos en silencio cuando la
//! descompresión falla. Acá se lee el stream crudo y se acepta ASCII85 o
//! ASCIIHex, solos o antes de `FlateDecode` sin predictor, además de Flate
//! solo y sin filtro. Cada etapa respeta el mismo límite de salida.
//! Cualquier otra cadena es `UnsupportedFilter`.
//!
//! Compatibilidad con `lopdf::decompress_zlib`: si zlib falla, se reintenta
//! deflate crudo sobre `raw[2..]` (checksum Adler32 roto, cabecera rota), con
//! el mismo techo. A diferencia de `lopdf`, **ninguna salida parcial se
//! acepta**: sólo cuenta un stream que llega a su bloque final.

use flate2::{Decompress, FlushDecompress, Status};
use lopdf::{Dictionary, Document, Object, ObjectId, Stream};

use crate::options::{BudgetMeter, EditOptions};
use crate::LimitKind;

/// Por qué no se pudo leer un stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StreamReadError {
    /// El `ObjectId` no resuelve.
    Missing,
    /// Resuelve, pero no es un stream.
    NotAStream,
    /// Filtro (o cadena de filtros, separada por coma) que no se soporta.
    UnsupportedFilter(String),
    /// Ni zlib ni deflate crudo llegan al final del stream, o el diccionario
    /// está malformado.
    Corrupt,
    /// La salida de **este** stream superaría el `max` recibido.
    TooLarge,
    /// Se agotó un límite acumulado: presupuesto de streams, bytes de la
    /// página (`DecompressedBytes`) o bytes de la llamada
    /// (`TotalDecompressedBytes`).
    Budget(LimitKind),
}

const CHUNK: usize = 16 * 1024;

/// Infla con `Decompress` de bajo nivel para saber si se llegó a
/// `StreamEnd`: `flate2::read::ZlibDecoder` no distingue un stream truncado
/// de uno completo. La salida nunca crece por encima de `max`: la suma se
/// hace con `checked_add` y se compara antes de `extend`.
fn inflate_with(raw: &[u8], zlib_header: bool, max: usize) -> Result<Vec<u8>, StreamReadError> {
    let mut d = Decompress::new(zlib_header);
    let mut out = Vec::new();
    let mut chunk = [0u8; CHUNK];
    loop {
        let consumed = usize::try_from(d.total_in()).map_err(|_| StreamReadError::Corrupt)?;
        let before_out = d.total_out();
        let status = d
            // `None`, NO `Finish`: con `Finish`, miniz_oxide devuelve error en
            // la segunda vuelta cuando la salida no cupo en un bloque (medido
            // el 2026-09-16: todo stream de más de 16 KB salía `Corrupt`).
            .decompress(&raw[consumed..], &mut chunk, FlushDecompress::None)
            .map_err(|_| StreamReadError::Corrupt)?;
        let produced =
            usize::try_from(d.total_out() - before_out).map_err(|_| StreamReadError::TooLarge)?;
        let len = out
            .len()
            .checked_add(produced)
            .ok_or(StreamReadError::TooLarge)?;
        if len > max {
            return Err(StreamReadError::TooLarge);
        }
        out.extend_from_slice(&chunk[..produced]);
        match status {
            Status::StreamEnd => return Ok(out),
            // Sin avance en ninguno de los dos lados: la entrada se acabó
            // antes del bloque final. Truncado, no completo.
            _ if produced == 0 && usize::try_from(d.total_in()).ok() == Some(consumed) => {
                return Err(StreamReadError::Corrupt);
            }
            _ => {}
        }
    }
}

/// Infla `raw` sin que la salida supere `max`. zlib primero; si falla por
/// `Corrupt` y hay más de dos bytes, deflate crudo sobre `raw[2..]` con el
/// mismo techo. `TooLarge` no reintenta. Entrada vacía → salida vacía, como
/// `lopdf`.
pub(crate) fn inflate_bounded(raw: &[u8], max: usize) -> Result<Vec<u8>, StreamReadError> {
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    match inflate_with(raw, true, max) {
        Err(StreamReadError::Corrupt) if raw.len() > 2 => inflate_with(&raw[2..], false, max),
        other => other,
    }
}

fn pdf_whitespace(byte: u8) -> bool {
    matches!(byte, 0 | 9 | 10 | 12 | 13 | 32)
}

fn append_bounded(out: &mut Vec<u8>, bytes: &[u8], max: usize) -> Result<(), StreamReadError> {
    if out.len().checked_add(bytes.len()).is_none_or(|n| n > max) {
        return Err(StreamReadError::TooLarge);
    }
    out.extend_from_slice(bytes);
    Ok(())
}

/// ASCII85 de PDF (sin el prefijo PostScript `<~`). EOF también cierra la
/// última tupla; tras `~>` no se consumen más bytes.
fn ascii85_bounded(raw: &[u8], max: usize) -> Result<Vec<u8>, StreamReadError> {
    let mut out = Vec::new();
    let mut value = 0u32;
    let mut count = 0;
    let mut input = raw.iter().copied();
    while let Some(byte) = input.next() {
        match byte {
            b if pdf_whitespace(b) => continue,
            b'~' => {
                if input.next() != Some(b'>') {
                    return Err(StreamReadError::Corrupt);
                }
                break;
            }
            b'z' if count == 0 => append_bounded(&mut out, &[0; 4], max)?,
            b'!'..=b'u' => {
                value = value
                    .checked_mul(85)
                    .and_then(|v| v.checked_add(u32::from(byte - b'!')))
                    .ok_or(StreamReadError::Corrupt)?;
                count += 1;
                if count == 5 {
                    append_bounded(&mut out, &value.to_be_bytes(), max)?;
                    value = 0;
                    count = 0;
                }
            }
            _ => return Err(StreamReadError::Corrupt),
        }
    }
    if count == 1 {
        return Err(StreamReadError::Corrupt);
    }
    if count > 1 {
        for _ in count..5 {
            value = value
                .checked_mul(85)
                .and_then(|v| v.checked_add(84))
                .ok_or(StreamReadError::Corrupt)?;
        }
        append_bounded(&mut out, &value.to_be_bytes()[..count - 1], max)?;
    }
    Ok(out)
}

fn asciihex_bounded(raw: &[u8], max: usize) -> Result<Vec<u8>, StreamReadError> {
    let mut out = Vec::new();
    let mut high = None;
    for &byte in raw {
        let nibble = match byte {
            b if pdf_whitespace(b) => continue,
            b'>' => break,
            b'0'..=b'9' => byte - b'0',
            b'a'..=b'f' => byte - b'a' + 10,
            b'A'..=b'F' => byte - b'A' + 10,
            _ => return Err(StreamReadError::Corrupt),
        };
        if let Some(h) = high.take() {
            append_bounded(&mut out, &[h << 4 | nibble], max)?;
        } else {
            high = Some(nibble);
        }
    }
    if let Some(h) = high {
        append_bounded(&mut out, &[h << 4], max)?;
    }
    Ok(out)
}

fn filter_names(
    doc: &Document,
    dict: &Dictionary,
    meter: &mut BudgetMeter,
) -> Result<Vec<String>, StreamReadError> {
    let name = |o: &Object| match o {
        Object::Name(n) => Ok(String::from_utf8_lossy(n).into_owned()),
        _ => Err(StreamReadError::Corrupt),
    };
    let resolved_name = |o: &Object| -> Result<String, StreamReadError> {
        match o {
            Object::Reference(id) => {
                meter.touch_object().map_err(StreamReadError::Budget)?;
                name(doc.get_object(*id).map_err(|_| StreamReadError::Corrupt)?)
            }
            other => name(other),
        }
    };
    match dict.get(b"Filter") {
        Err(_) => Ok(Vec::new()),
        Ok(Object::Array(items)) => items.iter().map(resolved_name).collect(),
        Ok(Object::Reference(id)) => {
            meter.touch_object().map_err(StreamReadError::Budget)?;
            let resolved = doc.get_object(*id).map_err(|_| StreamReadError::Corrupt)?;
            Ok(vec![name(resolved)?])
        }
        Ok(other) => Ok(vec![name(other)?]),
    }
}

/// `true` si la etapa de Flate declara un predictor (o no se puede saber).
fn has_predictor(
    doc: &Document,
    dict: &Dictionary,
    stage: usize,
    meter: &mut BudgetMeter,
) -> Result<bool, StreamReadError> {
    fn resolve<'a>(
        doc: &'a Document,
        object: &'a Object,
        meter: &mut BudgetMeter,
    ) -> Result<&'a Object, StreamReadError> {
        match object {
            Object::Reference(id) => {
                meter.touch_object().map_err(StreamReadError::Budget)?;
                doc.get_object(*id).map_err(|_| StreamReadError::Corrupt)
            }
            other => Ok(other),
        }
    }
    let Ok(parms) = dict.get(b"DecodeParms") else {
        return Ok(false);
    };
    let parms = resolve(doc, parms, meter)?;
    let parms = if let Object::Array(items) = parms {
        let Some(item) = items.get(stage) else {
            return Ok(false);
        };
        resolve(doc, item, meter)?
    } else {
        parms
    };
    match parms {
        Object::Null => Ok(false),
        Object::Dictionary(d) => match d.get(b"Predictor") {
            Ok(Object::Integer(p)) => Ok(*p > 1),
            Ok(_) => Ok(true),
            Err(_) => Ok(false),
        },
        _ => Ok(true),
    }
}

/// Lee el stream `id` descomprimido, sin superar `max` bytes de salida.
pub(crate) fn read_stream_bounded(
    doc: &Document,
    id: ObjectId,
    max: usize,
    meter: &mut BudgetMeter,
) -> Result<Vec<u8>, StreamReadError> {
    match doc.get_object(id) {
        Ok(Object::Stream(stream)) => read_bounded(doc, stream, max, meter),
        other => {
            meter.open_stream().map_err(StreamReadError::Budget)?;
            Err(match other {
                Ok(_) => StreamReadError::NotAStream,
                Err(_) => StreamReadError::Missing,
            })
        }
    }
}

/// Como [`read_stream_bounded`], con el stream ya resuelto.
pub(crate) fn read_bounded(
    doc: &Document,
    stream: &Stream,
    max: usize,
    meter: &mut BudgetMeter,
) -> Result<Vec<u8>, StreamReadError> {
    meter.open_stream().map_err(StreamReadError::Budget)?;
    let filters = filter_names(doc, &stream.dict, meter)?;
    // Valida toda la cadena antes de decodificar o reservar salida.
    let is_ascii = |name: &str| matches!(name, "ASCII85Decode" | "A85" | "ASCIIHexDecode" | "AHx");
    let is_flate = |name: &str| matches!(name, "FlateDecode" | "Fl");
    let supported = match filters.as_slice() {
        [] => true,
        [only] => is_ascii(only) || is_flate(only),
        [first, last] => is_ascii(first) && is_flate(last),
        _ => false,
    };
    if !supported {
        return Err(StreamReadError::UnsupportedFilter(filters.join(",")));
    }
    for (stage, filter) in filters.iter().enumerate() {
        if is_flate(filter) && has_predictor(doc, &stream.dict, stage, meter)? {
            return Err(StreamReadError::UnsupportedFilter(
                "FlateDecode+Predictor".into(),
            ));
        }
    }
    if filters.is_empty() {
        if stream.content.len() > max {
            return Err(StreamReadError::TooLarge);
        }
        return Ok(stream.content.clone());
    }
    let mut decoded = Vec::new();
    for (stage, filter) in filters.iter().enumerate() {
        let raw = if stage == 0 {
            &stream.content
        } else {
            &decoded
        };
        decoded = match filter.as_str() {
            "ASCII85Decode" | "A85" => ascii85_bounded(raw, max)?,
            "ASCIIHexDecode" | "AHx" => asciihex_bounded(raw, max)?,
            _ => inflate_bounded(raw, max)?,
        };
    }
    Ok(decoded)
}

/// Concatena los content streams de la página, separados por `\n` como manda
/// la especificación. El techo es **acumulado**: la página entera no supera
/// `max_decompressed_bytes`, y la llamada entera no supera
/// `ObjectBudget::max_total_decompressed_bytes`. Cada stream se infla con el
/// menor de los dos márgenes restantes, así que nunca se reserva por encima.
pub(crate) fn read_page_content_bounded(
    doc: &Document,
    page_id: ObjectId,
    opts: &EditOptions,
    meter: &mut BudgetMeter,
) -> Result<Vec<u8>, StreamReadError> {
    let mut out = Vec::new();
    for (index, id) in doc.get_page_contents(page_id).into_iter().enumerate() {
        if index > 0 {
            out.push(b'\n');
        }
        let page_left = opts.max_decompressed_bytes.saturating_sub(out.len());
        let call_left = meter.remaining_bytes().saturating_sub(out.len());
        let (cap, kind) = if call_left < page_left {
            (call_left, LimitKind::TotalDecompressedBytes)
        } else {
            (page_left, LimitKind::DecompressedBytes)
        };
        let part = match read_stream_bounded(doc, id, cap, meter) {
            Err(StreamReadError::TooLarge) => return Err(StreamReadError::Budget(kind)),
            other => other?,
        };
        out.extend_from_slice(&part);
        if out.len() > opts.max_decompressed_bytes {
            return Err(StreamReadError::Budget(LimitKind::DecompressedBytes));
        }
    }
    meter
        .charge_bytes(out.len())
        .map_err(StreamReadError::Budget)?;
    Ok(out)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::options::{BudgetMeter, ObjectBudget};
    use flate2::write::ZlibEncoder;
    use flate2::Compression;
    use lopdf::{dictionary, Document, Object, Stream};
    use std::io::Write;

    fn deflate(raw: &[u8]) -> Vec<u8> {
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        enc.write_all(raw).unwrap();
        enc.finish().unwrap()
    }

    fn doc_with_stream(dict: lopdf::Dictionary, content: Vec<u8>) -> (Document, lopdf::ObjectId) {
        let mut doc = Document::with_version("1.5");
        let id = doc.add_object(Stream::new(dict, content));
        (doc, id)
    }

    fn meter() -> BudgetMeter {
        BudgetMeter::new(&ObjectBudget::default())
    }

    #[test]
    fn ascii85_known_vector_zero_partial_and_end_marker() {
        assert_eq!(ascii85_bounded(b"9jqo^", 4).unwrap(), b"Man ");
        assert_eq!(ascii85_bounded(b"9jqo^~>ignored", 4).unwrap(), b"Man ");
        assert_eq!(ascii85_bounded(b"z~>", 4).unwrap(), [0; 4]);
        assert_eq!(ascii85_bounded(b"9`~>", 1).unwrap(), b"M");
        assert_eq!(ascii85_bounded(b"9jn~>", 2).unwrap(), b"Ma");
        assert_eq!(ascii85_bounded(b"9jqo~>", 3).unwrap(), b"Man");
        assert_eq!(
            ascii85_bounded(b"\0\t9j\nq\x0co\r^ ~>", 4).unwrap(),
            b"Man "
        );
        assert_eq!(ascii85_bounded(b"~>", 0).unwrap(), b"");
    }

    #[test]
    fn ascii85_invalid_input_is_corrupt() {
        for raw in [
            b"v~>".as_slice(),
            b"!z~>",
            b"!~>",
            b"uuuuu~>",
            b"uuuu~>",
            b"9jqo^~",
            b"9jqo^~x",
            b"\x0b",
        ] {
            assert_eq!(
                ascii85_bounded(raw, 100),
                Err(StreamReadError::Corrupt),
                "{raw:?}"
            );
        }
    }

    #[test]
    fn ascii_decoders_stop_at_the_limit() {
        for raw in [b"9jqo^~>".as_slice(), b"z~>"] {
            assert_eq!(ascii85_bounded(raw, 3), Err(StreamReadError::TooLarge));
        }
        assert_eq!(ascii85_bounded(b"9`~>", 0), Err(StreamReadError::TooLarge));
        assert_eq!(ascii85_bounded(b"zz~>", 4), Err(StreamReadError::TooLarge));
        assert_eq!(
            asciihex_bounded(b"abcd>", 1),
            Err(StreamReadError::TooLarge)
        );
        assert_eq!(asciihex_bounded(b"a>", 0), Err(StreamReadError::TooLarge));
    }

    #[test]
    fn asciihex_basic_odd_whitespace_and_end_marker() {
        assert_eq!(asciihex_bounded(b"4d616e20>", 4).unwrap(), b"Man ");
        assert_eq!(asciihex_bounded(b"aBc>", 2).unwrap(), [0xab, 0xc0]);
        assert_eq!(
            asciihex_bounded(b"\0\t4d 61\n6E\r2\x0c0>ignored", 4).unwrap(),
            b"Man "
        );
        assert_eq!(asciihex_bounded(b"4d", 1).unwrap(), b"M");
        assert_eq!(asciihex_bounded(b">", 0).unwrap(), b"");
        for raw in [b"0g>".as_slice(), b"<4d>", b"\x0b"] {
            assert_eq!(asciihex_bounded(raw, 10), Err(StreamReadError::Corrupt));
        }
    }

    #[test]
    fn inflate_stops_before_allocating_past_the_limit() {
        let raw = vec![0u8; 1024 * 1024];
        let packed = deflate(&raw);
        assert!(packed.len() < 4096, "el fixture debe ser chico comprimido");
        assert_eq!(
            inflate_bounded(&packed, 4096).unwrap_err(),
            StreamReadError::TooLarge
        );
        assert_eq!(
            inflate_bounded(&packed, raw.len()).unwrap().len(),
            raw.len()
        );
        // El borde exacto: raw.len() cabe, raw.len() - 1 no.
        assert_eq!(
            inflate_bounded(&packed, raw.len() - 1).unwrap_err(),
            StreamReadError::TooLarge
        );
    }

    #[test]
    fn corrupt_zlib_is_reported_not_passed_through() {
        // lopdf devolvería los bytes crudos en silencio; nosotros no.
        assert_eq!(
            inflate_bounded(b"esto no es zlib", 1 << 20).unwrap_err(),
            StreamReadError::Corrupt
        );
    }

    #[test]
    fn broken_adler32_still_reads_through_the_raw_deflate_fallback() {
        // Compatibilidad con lopdf::decompress_zlib: datos completos con el
        // checksum roto (típico de PDFs cifrados mal escritos) se editan hoy.
        let text = b"BT /F1 12 Tf 10 10 Td (hola) Tj ET".repeat(50);
        let mut packed = deflate(&text);
        let last = packed.len() - 1;
        packed[last] ^= 0xFF;
        // El fixture tiene que ejercitar el fallback de verdad: zlib solo falla.
        assert_eq!(
            inflate_with(&packed, true, 1 << 20).unwrap_err(),
            StreamReadError::Corrupt
        );
        assert_eq!(inflate_bounded(&packed, 1 << 20).unwrap(), text);
        // El fallback respeta el mismo techo.
        assert_eq!(
            inflate_bounded(&packed, 10).unwrap_err(),
            StreamReadError::TooLarge
        );
    }

    #[test]
    fn large_streams_are_read_across_many_chunks() {
        // Regresión medida: con FlushDecompress::Finish esto daba Corrupt.
        let big: Vec<u8> = (0..3_000_000u32)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8)
            .collect();
        let packed = deflate(&big);
        assert_eq!(inflate_bounded(&packed, big.len()).unwrap(), big);
        assert_eq!(
            inflate_bounded(&packed, big.len() - 1).unwrap_err(),
            StreamReadError::TooLarge
        );
        let mut bad_adler = packed.clone();
        let last = bad_adler.len() - 1;
        bad_adler[last] ^= 1;
        assert_eq!(inflate_bounded(&bad_adler, big.len()).unwrap(), big);
        // Sin los 4 bytes de Adler32 pero con el deflate completo: también se lee.
        assert_eq!(
            inflate_bounded(&packed[..packed.len() - 4], big.len()).unwrap(),
            big
        );
    }

    #[test]
    fn broken_zlib_header_still_reads_through_the_raw_deflate_fallback() {
        let mut packed = deflate(b"BT ET");
        packed[0] = 0x00;
        packed[1] = 0x00;
        assert_eq!(inflate_bounded(&packed, 1 << 20).unwrap(), b"BT ET");
    }

    #[test]
    fn truncated_stream_is_corrupt_not_a_silent_prefix() {
        // lopdf entrega el prefijo; reescribirlo borraría el resto de la página.
        let text: Vec<u8> = (0..20_000u32).flat_map(|i| i.to_le_bytes()).collect();
        let packed = deflate(&text);
        let cut = &packed[..packed.len() / 2];
        assert_eq!(
            inflate_bounded(cut, 1 << 20).unwrap_err(),
            StreamReadError::Corrupt
        );
    }

    #[test]
    fn empty_flate_stream_reads_as_empty_like_lopdf() {
        // lopdf::decompress_zlib devuelve vacío sin error para entrada vacía;
        // hay páginas en blanco con un /FlateDecode de longitud 0.
        assert_eq!(inflate_bounded(b"", 1 << 20).unwrap(), Vec::<u8>::new());
    }

    #[test]
    fn flate_stream_is_read() {
        let (doc, id) =
            doc_with_stream(dictionary! { "Filter" => "FlateDecode" }, deflate(b"BT ET"));
        assert_eq!(
            read_stream_bounded(&doc, id, 1 << 20, &mut meter()).unwrap(),
            b"BT ET"
        );
    }

    #[test]
    fn ascii_filters_and_aliases_work_alone_and_before_flate() {
        // Vectores independientes producidos con Python base64/zlib.
        for (name, plain, packed) in [
            (
                "ASCII85Decode",
                b"6<#'r;u~>".as_slice(),
                b"Garg^;/csF!!D$X:]~>".as_slice(),
            ),
            ("A85", b"6<#'r;u~>", b"Garg^;/csF!!D$X:]~>"),
            (
                "ASCIIHexDecode",
                b"4254204554>",
                b"789c730a51700d010003dd0150>",
            ),
            ("AHx", b"4254204554>", b"789c730a51700d010003dd0150>"),
        ] {
            for filter in [
                Object::Name(name.as_bytes().to_vec()),
                Object::Array(vec![Object::Name(name.as_bytes().to_vec())]),
            ] {
                let (doc, id) = doc_with_stream(dictionary! { "Filter" => filter }, plain.to_vec());
                assert_eq!(
                    read_stream_bounded(&doc, id, 100, &mut meter()).unwrap(),
                    b"BT ET",
                    "{name}"
                );
            }
            for flate in ["FlateDecode", "Fl"] {
                for parms in [
                    Object::Null,
                    Object::Array(vec![Object::Null, dictionary! { "Predictor" => 1 }.into()]),
                ] {
                    let dict = dictionary! {
                        "Filter" => vec![Object::Name(name.as_bytes().to_vec()), Object::Name(flate.as_bytes().to_vec())],
                        "DecodeParms" => parms
                    };
                    let (doc, id) = doc_with_stream(dict, packed.to_vec());
                    assert_eq!(
                        read_stream_bounded(&doc, id, 100, &mut meter()).unwrap(),
                        b"BT ET"
                    );
                    // La etapa ASCII ya supera este techo, aunque el texto final cabría.
                    assert_eq!(
                        read_stream_bounded(&doc, id, 5, &mut meter()),
                        Err(StreamReadError::TooLarge)
                    );
                }
            }
        }
    }

    #[test]
    fn chained_decoding_bounds_flate_output_and_charges_the_page_budget() {
        let raw = b"BT ET ".repeat(100);
        let packed = deflate(&raw);
        let encoded: String = packed.iter().map(|byte| format!("{byte:02x}")).collect();
        let (doc, id) = doc_with_stream(
            dictionary! {
                "Filter" => vec![Object::Name(b"AHx".to_vec()), Object::Name(b"FlateDecode".to_vec())]
            },
            encoded.into_bytes(),
        );
        assert!(packed.len() < raw.len() - 1);
        assert_eq!(
            read_stream_bounded(&doc, id, raw.len() - 1, &mut meter()),
            Err(StreamReadError::TooLarge)
        );
        let mut doc = doc;
        let page = doc.add_object(dictionary! { "Contents" => id });
        let opts = EditOptions::default();
        let mut meter = BudgetMeter::new(&ObjectBudget {
            max_total_decompressed_bytes: raw.len() * 2 - 1,
            ..ObjectBudget::default()
        });
        assert_eq!(
            read_page_content_bounded(&doc, page, &opts, &mut meter).unwrap(),
            raw
        );
        assert_eq!(meter.remaining_bytes(), raw.len() - 1);
        assert_eq!(
            read_page_content_bounded(&doc, page, &opts, &mut meter),
            Err(StreamReadError::Budget(LimitKind::TotalDecompressedBytes))
        );
    }

    #[test]
    fn chained_flate_predictor_is_checked_at_its_own_stage() {
        for indirect in [false, true] {
            let mut doc = Document::with_version("1.5");
            let predictor = dictionary! { "Predictor" => 12 };
            let predictor = if indirect {
                Object::Reference(doc.add_object(predictor))
            } else {
                predictor.into()
            };
            let parms = Object::Array(vec![Object::Null, predictor]);
            let parms = if indirect {
                Object::Reference(doc.add_object(parms))
            } else {
                parms
            };
            let id = doc.add_object(Stream::new(dictionary! {
                "Filter" => vec![Object::Name(b"A85".to_vec()), Object::Name(b"FlateDecode".to_vec())],
                "DecodeParms" => parms
            }, b"Garg^;/csF!!D$X:]~>".to_vec()));
            assert_eq!(
                read_stream_bounded(&doc, id, 100, &mut meter()),
                Err(StreamReadError::UnsupportedFilter(
                    "FlateDecode+Predictor".into()
                ))
            );
        }
    }

    #[test]
    fn raw_stream_is_read_and_bounded() {
        let (doc, id) = doc_with_stream(dictionary! {}, b"BT ET".to_vec());
        assert_eq!(
            read_stream_bounded(&doc, id, 1 << 20, &mut meter()).unwrap(),
            b"BT ET"
        );
        assert_eq!(
            read_stream_bounded(&doc, id, 2, &mut meter()).unwrap_err(),
            StreamReadError::TooLarge
        );
    }

    #[test]
    fn any_other_filter_is_unsupported_not_reimplemented() {
        let (doc, id) = doc_with_stream(dictionary! { "Filter" => "LZWDecode" }, vec![0, 1, 2]);
        assert_eq!(
            read_stream_bounded(&doc, id, 1 << 20, &mut meter()).unwrap_err(),
            StreamReadError::UnsupportedFilter("LZWDecode".into())
        );
        let chained = dictionary! {
            "Filter" => vec![Object::Name(b"FlateDecode".to_vec()), Object::Name(b"ASCII85Decode".to_vec())]
        };
        let (doc, id) = doc_with_stream(chained, vec![0, 1, 2]);
        assert_eq!(
            read_stream_bounded(&doc, id, 1 << 20, &mut meter()).unwrap_err(),
            StreamReadError::UnsupportedFilter("FlateDecode,ASCII85Decode".into())
        );
    }

    #[test]
    fn flate_with_predictor_is_unsupported() {
        let dict = dictionary! {
            "Filter" => "FlateDecode",
            "DecodeParms" => dictionary! { "Predictor" => 12, "Columns" => 4 }
        };
        let (doc, id) = doc_with_stream(dict, deflate(b"xxxx"));
        assert_eq!(
            read_stream_bounded(&doc, id, 1 << 20, &mut meter()).unwrap_err(),
            StreamReadError::UnsupportedFilter("FlateDecode+Predictor".into())
        );
    }

    #[test]
    fn indirect_flate_filter_is_resolved() {
        let mut doc = Document::with_version("1.5");
        let filter = doc.add_object(Object::Name(b"FlateDecode".to_vec()));
        let id = doc.add_object(Stream::new(
            dictionary! { "Filter" => Object::Reference(filter) },
            deflate(b"BT ET"),
        ));
        assert_eq!(
            read_stream_bounded(&doc, id, 1 << 20, &mut meter()).unwrap(),
            b"BT ET"
        );
    }

    #[test]
    fn indirect_decode_params_without_predictor_are_accepted() {
        let mut doc = Document::with_version("1.5");
        let parms = doc.add_object(dictionary! {});
        let id = doc.add_object(Stream::new(
            dictionary! {
                "Filter" => "FlateDecode", "DecodeParms" => Object::Reference(parms)
            },
            deflate(b"BT ET"),
        ));
        assert_eq!(
            read_stream_bounded(&doc, id, 1 << 20, &mut meter()).unwrap(),
            b"BT ET"
        );
    }

    #[test]
    fn indirect_decode_params_with_predictor_are_unsupported() {
        let mut doc = Document::with_version("1.5");
        let parms = doc.add_object(dictionary! { "Predictor" => 12 });
        let id = doc.add_object(Stream::new(
            dictionary! {
                "Filter" => "FlateDecode", "DecodeParms" => Object::Reference(parms)
            },
            deflate(b"BT ET"),
        ));
        assert!(matches!(
            read_stream_bounded(&doc, id, 1 << 20, &mut meter()),
            Err(StreamReadError::UnsupportedFilter(_))
        ));
    }

    #[test]
    fn broken_indirect_filter_is_corrupt() {
        let (doc, id) = doc_with_stream(
            dictionary! { "Filter" => Object::Reference((999, 0)) },
            vec![0, 1, 2],
        );
        assert_eq!(
            read_stream_bounded(&doc, id, 1 << 20, &mut meter()).unwrap_err(),
            StreamReadError::Corrupt
        );
    }

    #[test]
    fn missing_or_non_stream_objects_are_distinguished() {
        let mut doc = Document::with_version("1.5");
        let dict_id = doc.add_object(dictionary! { "A" => 1 });
        assert_eq!(
            read_stream_bounded(&doc, dict_id, 1 << 20, &mut meter()).unwrap_err(),
            StreamReadError::NotAStream
        );
        assert_eq!(
            read_stream_bounded(&doc, (999, 0), 1 << 20, &mut meter()).unwrap_err(),
            StreamReadError::Missing
        );
    }

    #[test]
    fn stream_budget_is_charged_per_open() {
        let (doc, id) = doc_with_stream(dictionary! {}, b"x".to_vec());
        let budget = ObjectBudget {
            max_streams: 1,
            ..ObjectBudget::default()
        };
        let mut m = BudgetMeter::new(&budget);
        assert!(read_stream_bounded(&doc, id, 1 << 20, &mut m).is_ok());
        assert_eq!(
            read_stream_bounded(&doc, id, 1 << 20, &mut m).unwrap_err(),
            StreamReadError::Budget(crate::LimitKind::Streams)
        );
    }

    /// Página con `/Contents [a b c]`, cada stream de `each` bytes crudos.
    fn page_with_streams(n: usize, each: usize) -> (Document, lopdf::ObjectId) {
        let mut doc = Document::with_version("1.5");
        let ids: Vec<Object> = (0..n)
            .map(|_| {
                Object::Reference(doc.add_object(Stream::new(dictionary! {}, vec![b' '; each])))
            })
            .collect();
        let page = doc.add_object(dictionary! { "Type" => "Page", "Contents" => ids });
        (doc, page)
    }

    #[test]
    fn page_limit_is_cumulative_not_per_stream() {
        // Tres streams de 40 bytes: cada uno cabe en 100, la página (122 con
        // los dos separadores) no.
        let (doc, page) = page_with_streams(3, 40);
        let opts = EditOptions {
            max_decompressed_bytes: 100,
            ..EditOptions::default()
        };
        assert_eq!(
            read_page_content_bounded(&doc, page, &opts, &mut meter()).unwrap_err(),
            StreamReadError::Budget(crate::LimitKind::DecompressedBytes)
        );
        let roomy = EditOptions {
            max_decompressed_bytes: 122,
            ..EditOptions::default()
        };
        assert_eq!(
            read_page_content_bounded(&doc, page, &roomy, &mut meter())
                .unwrap()
                .len(),
            122
        );
    }

    #[test]
    fn call_limit_accumulates_across_pages() {
        let (doc, page) = page_with_streams(1, 60);
        let budget = ObjectBudget {
            max_total_decompressed_bytes: 100,
            ..ObjectBudget::default()
        };
        let mut m = BudgetMeter::new(&budget);
        let opts = EditOptions::default();
        assert!(read_page_content_bounded(&doc, page, &opts, &mut m).is_ok());
        assert_eq!(
            read_page_content_bounded(&doc, page, &opts, &mut m).unwrap_err(),
            StreamReadError::Budget(crate::LimitKind::TotalDecompressedBytes)
        );
    }

    #[test]
    fn empty_first_stream_still_gets_a_separator() {
        let mut doc = Document::with_version("1.5");
        let a = doc.add_object(Stream::new(dictionary! {}, Vec::new()));
        let b = doc.add_object(Stream::new(dictionary! {}, b"BT ET".to_vec()));
        let page = doc.add_object(dictionary! { "Type" => "Page", "Contents" => vec![Object::Reference(a), Object::Reference(b)] });
        let out =
            read_page_content_bounded(&doc, page, &EditOptions::default(), &mut meter()).unwrap();
        assert_eq!(out, b"\nBT ET");
    }

    #[test]
    #[ignore]
    fn bounded_reader_matches_lopdf_on_corpus() {
        let root =
            std::env::var_os("GEMAPDF_CORPUS").expect("GEMAPDF_CORPUS debe apuntar al corpus");
        let mut files = Vec::new();
        fn collect(dir: &std::path::Path, files: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).expect("no se puede leer el corpus") {
                let path = entry.expect("entrada inválida").path();
                if path.is_dir() {
                    collect(&path, files);
                } else if path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
                    && !path
                        .file_stem()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .ends_with("_comprimido")
                    && !path
                        .file_stem()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .ends_with("_compressed")
                {
                    files.push(path);
                }
            }
        }
        collect(std::path::Path::new(&root), &mut files);
        files.sort();
        let mut equal = 0usize;
        let mut different = Vec::new();
        let mut errors = Vec::new();
        for path in files {
            let bytes = std::fs::read(&path).expect("no se puede leer PDF");
            let doc = match Document::load_mem(&bytes) {
                Ok(doc) => doc,
                Err(e) => {
                    errors.push(format!("{}: parse {e}", path.display()));
                    continue;
                }
            };
            for (number, page) in doc.get_pages() {
                let expected = match doc.get_page_content(page) {
                    Ok(bytes) => bytes,
                    Err(e) => {
                        errors.push(format!("{}:{}: lopdf {e}", path.display(), number));
                        continue;
                    }
                };
                let ids = doc.get_page_contents(page);
                match read_page_content_bounded(&doc, page, &EditOptions::default(), &mut meter()) {
                    Ok(actual) => {
                        let mut normalized = actual.clone();
                        if !ids.is_empty() {
                            normalized.push(b'\n');
                        }
                        if expected == normalized {
                            equal += 1;
                        } else {
                            different.push(format!(
                                "{}:{}: first actual={:?} expected={:?}",
                                path.display(),
                                number,
                                &actual[..actual.len().min(32)],
                                &expected[..expected.len().min(32)]
                            ));
                        }
                    }
                    Err(e) => errors.push(format!("{}:{}: {:?}", path.display(), number, e)),
                }
            }
        }
        println!("páginas iguales: {equal}");
        println!("páginas distintas: {}", different.len());
        for item in &different {
            println!("distinta {item}");
        }
        println!("errores: {}", errors.len());
        for item in &errors {
            println!("error {item}");
        }
        assert!(
            different.is_empty(),
            "{} páginas distintas",
            different.len()
        );
    }
}
