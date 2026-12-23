use crate::error::GemaError;
use lopdf::{dictionary, Document, Object, ObjectId, Stream, StringFormat};
use std::collections::{HashMap, HashSet};

/// Quita /Metadata del catálogo y /Info del trailer si `remove_metadata`.
pub fn strip_metadata(doc: &mut Document) {
    if let Ok(catalog) = doc.catalog_mut() {
        catalog.remove(b"Metadata");
    }
    doc.trailer.remove(b"Info");
}

/// Evita que `Document::compress` filtre el XMP del catálogo: los lectores XMP
/// esperan texto plano.
pub fn keep_xmp_plain(doc: &mut Document) {
    let id = doc
        .catalog()
        .and_then(|catalog| catalog.get(b"Metadata"))
        .and_then(Object::as_reference);
    if let Some(Object::Stream(xmp)) = id.ok().and_then(|id| doc.objects.get_mut(&id)) {
        xmp.allows_compression = false;
    }
}

/// Quita /PieceInfo (datos privados de aplicación) del catálogo, páginas,
/// nodos /Pages y diccionarios de streams. Devuelve las claves eliminadas;
/// los objetos huérfanos los elimina el `prune_objects` del cleanup habitual.
pub fn strip_piece_info(doc: &mut Document) -> usize {
    let mut removed = 0;
    if let Ok(catalog) = doc.catalog_mut() {
        removed += usize::from(catalog.remove(b"PieceInfo").is_some());
    }
    for obj in doc.objects.values_mut() {
        let dict = match obj {
            Object::Dictionary(dict)
                if matches!(
                    dict.get(b"Type").and_then(Object::as_name).ok(),
                    Some(b"Page" | b"Pages")
                ) =>
            {
                dict
            }
            Object::Stream(stream) => &mut stream.dict,
            _ => continue,
        };
        removed += usize::from(dict.remove(b"PieceInfo").is_some());
    }
    removed
}

/// Estampa la marca gemaPDF: `/Info` (Producer + Creator) y un `/Metadata` XMP
/// mínimo en el catálogo. Debe llamarse DESPUÉS de `cleanup_and_compress` para
/// que el stream XMP no se recomprima (los lectores XMP esperan texto plano).
pub fn brand_metadata(doc: &mut Document) {
    let producer = format!("gemaPDF {}", env!("CARGO_PKG_VERSION"));

    let info = dictionary! {
        "Producer" => Object::String(producer.clone().into_bytes(), StringFormat::Literal),
        "Creator" => Object::String(producer.clone().into_bytes(), StringFormat::Literal),
    };
    let info_id = doc.add_object(Object::Dictionary(info));
    doc.trailer.set("Info", Object::Reference(info_id));

    let xmp = build_xmp(&producer);
    let meta_id = doc.add_object(Object::Stream(Stream::new(
        dictionary! { "Type" => "Metadata", "Subtype" => "XML" },
        xmp,
    )));
    if let Ok(catalog) = doc.catalog_mut() {
        catalog.set("Metadata", Object::Reference(meta_id));
    }
}

/// Paquete XMP mínimo y bien formado con la marca gemaPDF.
fn build_xmp(producer: &str) -> Vec<u8> {
    format!(
        r#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:pdf="http://ns.adobe.com/pdf/1.3/"
    xmlns:xmp="http://ns.adobe.com/xap/1.0/"
    xmlns:dc="http://purl.org/dc/elements/1.1/">
   <pdf:Producer>{producer}</pdf:Producer>
   <xmp:CreatorTool>{producer}</xmp:CreatorTool>
   <dc:format>application/pdf</dc:format>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>
<?xpacket end="w"?>"#
    )
    .into_bytes()
}

/// Reemplaza recursivamente cada `Reference(id)` según `map` (dup → canónico).
fn remap_refs(obj: &mut Object, map: &HashMap<ObjectId, ObjectId>) {
    match obj {
        Object::Reference(id) => {
            if let Some(&canon) = map.get(id) {
                *id = canon;
            }
        }
        Object::Array(items) => {
            for it in items.iter_mut() {
                remap_refs(it, map);
            }
        }
        Object::Dictionary(d) => {
            for (_, v) in d.iter_mut() {
                remap_refs(v, map);
            }
        }
        Object::Stream(s) => {
            for (_, v) in s.dict.iter_mut() {
                remap_refs(v, map);
            }
        }
        _ => {}
    }
}

/// Deduplica objetos-stream INTERCAMBIABLES (mismo contenido byte-idéntico Y mismo
/// dict): repunta todas las referencias a un único canónico; los duplicados quedan
/// huérfanos y los borra el `prune_objects` posterior. Típico en merges que
/// embeben la misma fuente/imagen muchas veces. Seguro: sólo colapsa objetos
/// realmente equivalentes, así que no cambia el render.
pub fn dedupe_streams(doc: &mut Document) {
    // Agrupar por contenido byte-idéntico (los duplicados reales son pocos).
    let mut by_content: HashMap<&[u8], Vec<ObjectId>> = HashMap::new();
    for (id, obj) in doc.objects.iter() {
        if let Object::Stream(s) = obj {
            by_content
                .entry(s.content.as_slice())
                .or_default()
                .push(*id);
        }
    }
    // dup_id → canónico, sólo entre streams cuyo DICT también es idéntico.
    let mut remap: HashMap<ObjectId, ObjectId> = HashMap::new();
    for ids in by_content.values() {
        if ids.len() < 2 {
            continue;
        }
        // Representantes por dict distinto (los grupos son chicos → lineal ok).
        let mut canon: Vec<ObjectId> = Vec::new();
        for &id in ids {
            let Some(Object::Stream(s)) = doc.objects.get(&id) else {
                continue;
            };
            let mut matched = None;
            for &c in &canon {
                if let Some(Object::Stream(cs)) = doc.objects.get(&c) {
                    if cs.dict == s.dict {
                        matched = Some(c);
                        break;
                    }
                }
            }
            match matched {
                Some(c) => {
                    remap.insert(id, c);
                }
                None => canon.push(id),
            }
        }
    }
    if remap.is_empty() {
        return;
    }
    // Repuntar todas las referencias del documento y del trailer.
    for obj in doc.objects.values_mut() {
        remap_refs(obj, &remap);
    }
    for (_, v) in doc.trailer.iter_mut() {
        remap_refs(v, &remap);
    }
}

/// Clave máxima por imagen (un diccionario normal son cientos de bytes más un
/// perfil ICC de pocos MiB) y total por documento. La imagen que no cabe no se
/// deduplica.
const MAX_KEY_BYTES: usize = 8 * 1024 * 1024;
const MAX_TOTAL_KEY_BYTES: usize = 512 * 1024 * 1024;

/// Serialización canónica de un objeto para comparar por valor: resuelve
/// referencias (con tope de profundidad) y ordena las claves de diccionario.
/// Ante una referencia rota escribe un marcador que nunca coincide con un valor
/// real, de modo que no fusiona por error. `None` si es demasiado profunda o se
/// pasa de `max` bytes: resolver referencias compartidas puede crecer exponencialmente.
fn canonical_key(
    doc: &Document,
    obj: &Object,
    out: &mut Vec<u8>,
    depth: u8,
    max: usize,
) -> Option<()> {
    // Todo nodo escribe al menos un byte: acotar la clave acota el trabajo.
    if depth > 16 || out.len() > max {
        return None;
    }
    match obj {
        Object::Reference(id) => match doc.get_object(*id) {
            Ok(target) => canonical_key(doc, target, out, depth + 1, max)?,
            Err(_) => {
                out.extend_from_slice(b"!ref");
                out.extend_from_slice(&id.0.to_le_bytes());
                out.extend_from_slice(&id.1.to_le_bytes());
            }
        },
        Object::Dictionary(dict) => {
            let mut keys: Vec<&Vec<u8>> = dict.iter().map(|(k, _)| k).collect();
            keys.sort();
            out.push(b'<');
            for key in keys {
                out.push(b'/');
                out.extend_from_slice(key);
                out.push(b' ');
                if let Ok(value) = dict.get(key) {
                    canonical_key(doc, value, out, depth + 1, max)?;
                }
            }
            out.push(b'>');
        }
        Object::Stream(stream) => {
            let mut dict = stream.dict.clone();
            dict.remove(b"Length");
            out.extend_from_slice(b"stream");
            canonical_key(doc, &Object::Dictionary(dict), out, depth + 1, max)?;
            out.extend_from_slice(&(stream.content.len() as u64).to_le_bytes());
            out.extend_from_slice(&stream.content);
        }
        Object::Array(items) => {
            out.push(b'[');
            for item in items {
                canonical_key(doc, item, out, depth + 1, max)?;
                out.push(b' ');
            }
            out.push(b']');
        }
        Object::Null => out.push(b'n'),
        Object::Boolean(value) => out.extend_from_slice(if *value { b"T" } else { b"F" }),
        Object::Integer(value) => {
            out.push(b'i');
            out.extend_from_slice(&value.to_le_bytes());
        }
        Object::Real(value) => {
            out.push(b'r');
            out.extend_from_slice(&value.to_le_bytes());
        }
        Object::Name(name) => {
            out.push(b'/');
            out.extend_from_slice(&(name.len() as u64).to_le_bytes());
            out.extend_from_slice(name);
        }
        Object::String(bytes, _) => {
            out.push(b'(');
            out.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
            out.extend_from_slice(bytes);
        }
    }
    Some(())
}

/// Resultado incremental de la deduplicación opt-in de XObjects de imagen.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ImageDedupeStats {
    /// Objetos de imagen repuntados a un objeto canónico.
    pub images_removed: usize,
    /// Suma de los bytes codificados de los streams que quedaron huérfanos.
    pub stream_bytes_removed: u64,
}

/// Deduplica XObjects de imagen con contenido codificado byte-idéntico y
/// semántica de render equivalente que el cleanup genérico no uniría por sí
/// solo. Sólo ignora claves de bookkeeping que no afectan la apariencia;
/// cualquier diferencia restante (ColorSpace, Filter, DecodeParms, Decode,
/// Interpolate, OC, etc.) conserva objetos separados. Los streams cuyo
/// diccionario completo ya es idéntico se dejan al [`dedupe_streams`] habitual
/// y no inflan estas estadísticas incrementales.
///
/// Por seguridad se excluyen imágenes preservadas de firmas/sellos, imágenes
/// con `/SMask` y objetos usados como `/SMask`. Los duplicados quedan huérfanos
/// y los elimina el `prune_objects` de [`cleanup_and_compress`].
pub fn dedupe_images(
    doc: &mut Document,
    preserved_ids: &HashSet<ObjectId>,
    smask_ids: &HashSet<ObjectId>,
) -> ImageDedupeStats {
    fn render_dict(stream: &Stream) -> lopdf::Dictionary {
        let mut dict = stream.dict.clone();
        // /Length describe el almacenamiento del stream. Las demás son
        // metainformación de aplicación/documento, no parámetros de pintura.
        for key in [
            b"Length".as_slice(),
            b"Type",
            b"Name",
            b"Metadata",
            b"PieceInfo",
            b"LastModified",
        ] {
            dict.remove(key);
        }
        dict
    }

    fn eligible(
        id: ObjectId,
        stream: &Stream,
        preserved_ids: &HashSet<ObjectId>,
        smask_ids: &HashSet<ObjectId>,
    ) -> bool {
        stream
            .dict
            .get(b"Subtype")
            .and_then(Object::as_name)
            .is_ok_and(|name| name == b"Image")
            && !preserved_ids.contains(&id)
            && !smask_ids.contains(&id)
            && match stream.dict.get(b"SMask") {
                Err(_) => true,
                Ok(Object::Name(name)) => name == b"None",
                Ok(_) => false,
            }
    }

    let mut by_content: HashMap<&[u8], Vec<ObjectId>> = HashMap::new();
    for (&id, obj) in &doc.objects {
        let Object::Stream(stream) = obj else {
            continue;
        };
        if eligible(id, stream, preserved_ids, smask_ids) {
            by_content
                .entry(stream.content.as_slice())
                .or_default()
                .push(id);
        }
    }

    let mut remap = HashMap::new();
    let mut stats = ImageDedupeStats::default();
    let mut budget = MAX_TOTAL_KEY_BYTES;
    for ids in by_content.values() {
        if ids.len() < 2 {
            continue;
        }
        let mut canonical: Vec<(ObjectId, Vec<u8>)> = Vec::new();
        for &id in ids {
            let Some(Object::Stream(stream)) = doc.objects.get(&id) else {
                continue;
            };
            // Comparación por VALOR: las referencias se resuelven, así un
            // ColorSpace nombre vs ref al mismo nombre, o dos ICC con los mismos
            // bytes, cuentan como iguales.
            let mut dict = Vec::new();
            let render = Object::Dictionary(render_dict(stream));
            let key = canonical_key(doc, &render, &mut dict, 0, MAX_KEY_BYTES.min(budget));
            budget = budget.saturating_sub(dict.len());
            if key.is_none() {
                continue;
            }
            if let Some(canonical_id) = canonical
                .iter()
                .find(|(_, candidate)| *candidate == dict)
                .map(|(id, _)| *id)
            {
                let already_handled_generically = doc
                    .objects
                    .get(&canonical_id)
                    .and_then(|obj| obj.as_stream().ok())
                    .is_some_and(|canonical_stream| canonical_stream.dict == stream.dict);
                if already_handled_generically {
                    continue;
                }
                remap.insert(id, canonical_id);
                stats.images_removed += 1;
                stats.stream_bytes_removed = stats
                    .stream_bytes_removed
                    .saturating_add(stream.content.len() as u64);
            } else {
                canonical.push((id, dict));
            }
        }
    }

    if !remap.is_empty() {
        for obj in doc.objects.values_mut() {
            remap_refs(obj, &remap);
        }
        for (_, value) in doc.trailer.iter_mut() {
            remap_refs(value, &remap);
        }
    }
    stats
}

/// Techo histórico de bytes inflados (anti zip-bomb) al re-comprimir un stream.
pub(crate) const REFLATE_MAX_RAW: u64 = 256 * 1024 * 1024; // 256 MiB

/// Re-Flatea a nivel máximo los streams no-imagen ya `FlateDecode` cuyo
/// productor comprimió mal (p. ej. nivel 1 "fast" — típico de generadores de
/// planos: en el corpus real un content stream de 1.13 MB baja a 0.87 MB).
///
/// Lossless por construcción: los bytes DECODIFICADOS no cambian, así que el
/// render es idéntico (content streams, forms, fuentes — `Length1` refiere a
/// los bytes decodificados y sigue válido). `lopdf::Stream::compress` no cubre
/// este caso: sólo comprime streams SIN `/Filter`.
///
/// Alcance: sólo `/Filter FlateDecode` único, no-imagen (las imágenes son del
/// pipeline por-imagen y las preservadas deben salir byte-idénticas), de
/// cualquier tamaño: el ahorro agregado vive también en los streams chicos
/// (medido con qpdf nivel 9: −1,5 % del corpus). Conserva el resultado sólo si
/// achica (piso por-stream, nunca crece); zlib corrupto o salida desmedida →
/// intacto.
///
/// `/DecodeParms` (predictores PNG/TIFF) SÍ se admite sin reinterpretarlo: el
/// predictor se aplica sobre los bytes que salen de Flate, y esta función sólo
/// sustituye la capa Flate por otra que inflada produce exactamente los mismos
/// bytes. El dict (incluido `/DecodeParms`) no se toca, así que el predictor
/// sigue operando sobre la misma entrada.
#[cfg(test)]
pub fn reflate_streams(doc: &mut Document, max_raw_bytes: u64) -> usize {
    reflate_streams_normalizing(doc, max_raw_bytes, &HashSet::new())
}

/// Ids de los content streams que admiten la normalización léxica: los
/// `/Contents` de cada página (cada stream del array por separado, nunca
/// fundidos: tras el dedupe varias páginas pueden compartir uno) y los Form
/// XObjects. Un stream se procesa una sola vez por id y su cambio vale para
/// todos sus usuarios, porque sólo es léxico.
fn content_stream_ids(doc: &Document) -> HashSet<ObjectId> {
    let mut ids = HashSet::new();
    for page_id in doc.get_pages().into_values() {
        ids.extend(doc.get_page_contents(page_id));
    }
    for (&id, obj) in &doc.objects {
        if let Object::Stream(s) = obj {
            if s.dict.get(b"Subtype").and_then(|o| o.as_name()).ok() == Some(b"Form".as_slice()) {
                ids.insert(id);
            }
        }
    }
    ids
}

/// Como `reflate_streams`, pero a los streams de `normalize` (si no tienen
/// `/DecodeParms`) les normaliza antes la escritura de los números
/// (`crate::lexical`), sin pérdida. Se conserva sólo si achica.
fn reflate_streams_normalizing(
    doc: &mut Document,
    max_raw_bytes: u64,
    normalize: &HashSet<ObjectId>,
) -> usize {
    use flate2::read::ZlibDecoder;
    use flate2::write::ZlibEncoder;
    use flate2::Compression;
    use std::io::{Read, Write};

    let mut skipped_by_limit = 0usize;
    for (id, obj) in doc.objects.iter_mut() {
        let Object::Stream(s) = obj else { continue };
        let dict = &s.dict;
        let lexical = normalize.contains(id) && !dict.has(b"DecodeParms");
        let is_plain_flate =
            matches!(dict.get(b"Filter"), Ok(Object::Name(n)) if n == b"FlateDecode");
        if !is_plain_flate
            || dict.get(b"Subtype").and_then(|o| o.as_name()).ok() == Some(b"Image".as_slice())
        {
            continue;
        }
        // Inflar acotado: un zip-bomb no debe reventar memoria.
        let mut raw = Vec::new();
        let mut dec = ZlibDecoder::new(s.content.as_slice()).take(max_raw_bytes.saturating_add(1));
        if dec.read_to_end(&mut raw).is_err() {
            continue; // corrupto → intacto
        }
        if raw.len() as u64 > max_raw_bytes {
            skipped_by_limit = skipped_by_limit.saturating_add(1);
            continue; // excesivo → intacto
        }
        if lexical {
            if let Some(normalized) = crate::lexical::normalize_content(&raw) {
                raw = normalized;
            }
        }
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::best());
        if enc.write_all(&raw).is_err() {
            continue;
        }
        let Ok(best) = enc.finish() else { continue };
        if best.len() < s.content.len() {
            s.set_content(best);
        }
    }
    skipped_by_limit
}

/// Deduplica streams idénticos, recomprime todos los streams (Flate) y elimina
/// objetos huérfanos. El dedup va ANTES del prune para que los duplicados
/// repuntados queden sin referencias y se borren; el re-Flate va tras el prune
/// (menos streams = menos CPU) y antes de `doc.compress()` (que sólo cubre
/// streams sin filtro).
pub fn cleanup_and_compress(
    doc: &mut Document,
    recompress_streams: bool,
    max_stream_bytes: u64,
) -> usize {
    dedupe_streams(doc);
    doc.prune_objects();
    if recompress_streams {
        let content_ids = content_stream_ids(doc);
        let skipped_by_limit = reflate_streams_normalizing(doc, max_stream_bytes, &content_ids);
        doc.compress();
        skipped_by_limit
    } else {
        0
    }
}

/// Serializa el documento a bytes con object streams + xref streams.
pub fn serialize(doc: &mut Document) -> Result<Vec<u8>, GemaError> {
    let mut buf = Vec::new();
    // save_modern = object streams + xref streams. lopdf sube doc.version a
    // "1.5" por sí mismo si hace falta (los object streams lo exigen).
    doc.save_modern(&mut buf)
        .map_err(|e| GemaError::Io(e.to_string()))?;
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::{dictionary, Document, Object, Stream};

    #[test]
    fn strip_piece_info_covers_catalog_pages_and_all_streams() {
        let mut doc = doc_with_uncompressed_content();
        doc.catalog_mut().unwrap().set("PieceInfo", Object::Null);
        for obj in doc.objects.values_mut() {
            match obj {
                Object::Dictionary(dict)
                    if matches!(
                        dict.get(b"Type").and_then(Object::as_name).ok(),
                        Some(b"Page" | b"Pages")
                    ) =>
                {
                    dict.set("PieceInfo", Object::Null);
                }
                Object::Stream(stream) => stream.dict.set("PieceInfo", Object::Null),
                _ => {}
            }
        }
        for subtype in ["Form", "Image"] {
            doc.add_object(Stream::new(
                dictionary! { "Subtype" => subtype, "PieceInfo" => Object::Null },
                Vec::new(),
            ));
        }
        let unrelated_id = doc.add_object(dictionary! { "PieceInfo" => Object::Null });

        assert_eq!(strip_piece_info(&mut doc), 6);
        for (&id, obj) in &doc.objects {
            if id == unrelated_id {
                assert!(obj.as_dict().unwrap().has(b"PieceInfo"));
                continue;
            }
            match obj {
                Object::Dictionary(dict) => assert!(!dict.has(b"PieceInfo")),
                Object::Stream(stream) => assert!(!stream.dict.has(b"PieceInfo")),
                _ => {}
            }
        }
        assert_eq!(strip_piece_info(&mut doc), 0);
    }

    fn doc_with_uncompressed_content() -> Document {
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        // contenido grande y repetitivo → comprime bien
        let content = b"BT /F1 12 Tf (AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA) Tj ET".repeat(50);
        let content_id = doc.add_object(Stream::new(dictionary! {}, content));
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages_id, "Contents" => content_id,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        });
        doc.objects.insert(
            pages_id,
            Object::Dictionary(dictionary! {
                "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1,
            }),
        );
        let catalog_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        doc.trailer.set("Root", catalog_id);
        doc
    }

    #[test]
    fn compression_shrinks_repetitive_content() {
        let mut doc = doc_with_uncompressed_content();
        let mut before = Vec::new();
        doc.save_to(&mut before).unwrap();

        let mut doc2 = doc_with_uncompressed_content();
        cleanup_and_compress(&mut doc2, true, REFLATE_MAX_RAW);
        let after = serialize(&mut doc2).unwrap();

        assert!(
            after.len() < before.len(),
            "after={} before={}",
            after.len(),
            before.len()
        );
        // sigue siendo un PDF parseable
        assert!(Document::load_mem(&after).is_ok());
    }

    #[test]
    fn dedupe_merges_identical_streams() {
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        // dos "fuentes" byte-idénticas (mismo dict + contenido)
        let font_bytes = b"FONTPROGRAMDATA".repeat(100);
        let f1 = doc.add_object(Stream::new(
            dictionary! { "Length1" => 1500 },
            font_bytes.clone(),
        ));
        let f2 = doc.add_object(Stream::new(
            dictionary! { "Length1" => 1500 },
            font_bytes.clone(),
        ));
        let content_id = doc.add_object(Stream::new(dictionary! {}, b"BT ET".to_vec()));
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages_id, "Contents" => content_id,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            // ambas fuentes referenciadas desde recursos
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => f1, "F2" => f2 } },
        });
        doc.objects.insert(
            pages_id,
            Object::Dictionary(dictionary! {
                "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1,
            }),
        );
        let catalog_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        doc.trailer.set("Root", catalog_id);

        dedupe_streams(&mut doc);
        doc.prune_objects();

        // los dos streams idénticos colapsan a uno (el otro queda huérfano y prune lo borra)
        let remaining = [f1, f2]
            .iter()
            .filter(|id| doc.objects.contains_key(id))
            .count();
        assert_eq!(remaining, 1, "dos streams idénticos deben colapsar a uno");

        // el doc sigue parseando tras repuntar referencias
        let out = serialize(&mut doc).unwrap();
        assert!(
            Document::load_mem(&out).is_ok(),
            "el output debe re-parsear"
        );
    }

    #[test]
    fn dedupe_keeps_distinct_streams() {
        // streams con MISMO contenido pero DICT distinto no deben colapsar.
        let mut doc = Document::with_version("1.5");
        let body = b"SAMEBYTES".repeat(50);
        let a = doc.add_object(Stream::new(dictionary! { "Length1" => 1 }, body.clone()));
        let b = doc.add_object(Stream::new(dictionary! { "Length1" => 2 }, body.clone()));
        let catalog_id = doc.add_object(dictionary! { "Type" => "Catalog", "A" => a, "B" => b });
        doc.trailer.set("Root", catalog_id);
        dedupe_streams(&mut doc);
        assert!(
            doc.objects.contains_key(&a) && doc.objects.contains_key(&b),
            "dicts distintos no deben deduplicarse"
        );
    }

    fn image_stream(extra: lopdf::Dictionary, content: &[u8]) -> Stream {
        let mut dict = dictionary! {
            "Type" => "XObject", "Subtype" => "Image",
            "Width" => 2, "Height" => 2,
            "BitsPerComponent" => 8, "ColorSpace" => "DeviceRGB",
            "Filter" => "DCTDecode",
        };
        for (key, value) in extra.iter() {
            dict.set(key.clone(), value.clone());
        }
        Stream::new(dict, content.to_vec())
    }

    #[test]
    fn image_dedupe_ignores_non_render_bookkeeping() {
        let mut doc = Document::with_version("1.5");
        let metadata_a = doc.add_object(Stream::new(dictionary! {}, b"meta a".to_vec()));
        let metadata_b = doc.add_object(Stream::new(dictionary! {}, b"meta b".to_vec()));
        let bytes = b"identical encoded image";
        let a = doc.add_object(image_stream(
            dictionary! { "Name" => "ImA", "Metadata" => metadata_a },
            bytes,
        ));
        let b = doc.add_object(image_stream(
            dictionary! { "Name" => "ImB", "Metadata" => metadata_b },
            bytes,
        ));
        let root = doc.add_object(dictionary! { "Type" => "Catalog", "A" => a, "B" => b });
        doc.trailer.set("Root", root);

        let stats = dedupe_images(&mut doc, &HashSet::new(), &HashSet::new());
        assert_eq!(stats.images_removed, 1);
        assert_eq!(stats.stream_bytes_removed, bytes.len() as u64);
        let catalog = doc.get_object(root).unwrap().as_dict().unwrap();
        assert_eq!(catalog.get(b"A").unwrap(), catalog.get(b"B").unwrap());

        doc.prune_objects();
        assert_eq!(
            [a, b]
                .iter()
                .filter(|id| doc.objects.contains_key(id))
                .count(),
            1
        );
    }

    #[test]
    fn image_dedupe_compares_resolved_values_and_ignores_type() {
        let mut doc = Document::with_version("1.5");
        let bytes = b"identical encoded image";
        let rgb_ref = doc.add_object(Object::Name(b"DeviceRGB".to_vec()));
        let icc_a = doc.add_object(Stream::new(
            dictionary! { "N" => 3 },
            b"icc profile".to_vec(),
        ));
        let icc_b = doc.add_object(Stream::new(
            dictionary! { "N" => 3 },
            b"icc profile".to_vec(),
        ));
        let a = doc.add_object(image_stream(dictionary! { "Type" => "XObject" }, bytes));
        let mut untyped = image_stream(dictionary! { "ColorSpace" => rgb_ref }, bytes);
        untyped.dict.remove(b"Type");
        let b = doc.add_object(untyped);
        let c = doc.add_object(image_stream(
            dictionary! { "ColorSpace" => vec![Object::Name(b"ICCBased".to_vec()), Object::Reference(icc_a)] },
            b"icc image",
        ));
        let d = doc.add_object(image_stream(
            dictionary! { "ColorSpace" => vec![Object::Name(b"ICCBased".to_vec()), Object::Reference(icc_b)] },
            b"icc image",
        ));
        let root = doc.add_object(
            dictionary! { "Type" => "Catalog", "A" => a, "B" => b, "C" => c, "D" => d },
        );
        doc.trailer.set("Root", root);

        let stats = dedupe_images(&mut doc, &HashSet::new(), &HashSet::new());
        assert_eq!(stats.images_removed, 2);
        let catalog = doc.get_object(root).unwrap().as_dict().unwrap();
        assert_eq!(catalog.get(b"A").unwrap(), catalog.get(b"B").unwrap());
        assert_eq!(catalog.get(b"C").unwrap(), catalog.get(b"D").unwrap());
    }

    #[test]
    fn image_dedupe_keeps_interpolate_and_decode_differences() {
        let mut doc = Document::with_version("1.5");
        let bytes = b"same bytes";
        let a = doc.add_object(image_stream(dictionary! {}, bytes));
        let b = doc.add_object(image_stream(dictionary! { "Interpolate" => true }, bytes));
        let c = doc.add_object(image_stream(
            dictionary! { "Decode" => vec![1.into(), 0.into(), 1.into(), 0.into(), 1.into(), 0.into()] },
            bytes,
        ));
        let root =
            doc.add_object(dictionary! { "Type" => "Catalog", "A" => a, "B" => b, "C" => c });
        doc.trailer.set("Root", root);
        let stats = dedupe_images(&mut doc, &HashSet::new(), &HashSet::new());
        assert_eq!(stats, ImageDedupeStats::default());
    }

    #[test]
    fn image_dedupe_keeps_different_render_semantics() {
        let mut doc = Document::with_version("1.5");
        let bytes = b"same bytes";
        let rgb = doc.add_object(image_stream(dictionary! {}, bytes));
        let gray = doc.add_object(image_stream(
            dictionary! { "ColorSpace" => "DeviceGray" },
            bytes,
        ));
        let root = doc.add_object(dictionary! { "Type" => "Catalog", "A" => rgb, "B" => gray });
        doc.trailer.set("Root", root);

        let stats = dedupe_images(&mut doc, &HashSet::new(), &HashSet::new());
        assert_eq!(stats, ImageDedupeStats::default());
        let catalog = doc.get_object(root).unwrap().as_dict().unwrap();
        assert_ne!(catalog.get(b"A").unwrap(), catalog.get(b"B").unwrap());
    }

    #[test]
    fn image_dedupe_does_not_report_exact_streams_handled_by_generic_cleanup() {
        let mut doc = Document::with_version("1.5");
        let bytes = b"same bytes";
        let a = doc.add_object(image_stream(dictionary! {}, bytes));
        let b = doc.add_object(image_stream(dictionary! {}, bytes));
        let root = doc.add_object(dictionary! { "Type" => "Catalog", "A" => a, "B" => b });
        doc.trailer.set("Root", root);

        let stats = dedupe_images(&mut doc, &HashSet::new(), &HashSet::new());
        assert_eq!(stats, ImageDedupeStats::default());
        let catalog = doc.get_object(root).unwrap().as_dict().unwrap();
        assert_ne!(catalog.get(b"A").unwrap(), catalog.get(b"B").unwrap());

        dedupe_streams(&mut doc);
        let catalog = doc.get_object(root).unwrap().as_dict().unwrap();
        assert_eq!(catalog.get(b"A").unwrap(), catalog.get(b"B").unwrap());
    }

    #[test]
    fn image_dedupe_excludes_preserved_and_transparency_images() {
        let mut doc = Document::with_version("1.5");
        let bytes = b"same bytes";
        let preserved_a = doc.add_object(image_stream(dictionary! {}, bytes));
        let preserved_b = doc.add_object(image_stream(dictionary! {}, bytes));
        let mask_a = doc.add_object(image_stream(dictionary! { "ImageMask" => true }, bytes));
        let mask_b = doc.add_object(image_stream(dictionary! { "ImageMask" => true }, bytes));
        let base_a = doc.add_object(image_stream(dictionary! { "SMask" => mask_a }, bytes));
        let base_b = doc.add_object(image_stream(dictionary! { "SMask" => mask_a }, bytes));
        let root = doc.add_object(dictionary! {
            "Type" => "Catalog", "P1" => preserved_a, "P2" => preserved_b,
            "M1" => mask_a, "M2" => mask_b, "B1" => base_a, "B2" => base_b,
        });
        doc.trailer.set("Root", root);
        let preserved = HashSet::from([preserved_a, preserved_b]);
        let masks = HashSet::from([mask_a, mask_b]);

        let stats = dedupe_images(&mut doc, &preserved, &masks);
        assert_eq!(stats, ImageDedupeStats::default());
        let catalog = doc.get_object(root).unwrap().as_dict().unwrap();
        for (left, right) in [(b"P1", b"P2"), (b"M1", b"M2"), (b"B1", b"B2")] {
            assert_ne!(catalog.get(left).unwrap(), catalog.get(right).unwrap());
        }
    }

    #[test]
    fn brand_metadata_stamps_gemapdf() {
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 10.into(), 10.into()],
        });
        doc.objects.insert(
            pages_id,
            Object::Dictionary(
                dictionary! { "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1 },
            ),
        );
        let cat = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        doc.trailer.set("Root", cat);

        brand_metadata(&mut doc);

        // /Info con Producer que contiene gemaPDF
        let info_ref = doc.trailer.get(b"Info").unwrap();
        let (_, info) = doc.dereference(info_ref).unwrap();
        let producer = info.as_dict().unwrap().get(b"Producer").unwrap();
        if let Object::String(b, _) = producer {
            assert!(
                String::from_utf8_lossy(b).contains("gemaPDF"),
                "Producer debe llevar gemaPDF"
            );
        } else {
            panic!("Producer debe ser string literal");
        }

        // /Metadata XMP en el catálogo, con gemaPDF en el texto
        let meta_ref = doc.catalog().unwrap().get(b"Metadata").unwrap();
        let (_, meta) = doc.dereference(meta_ref).unwrap();
        let xmp = &meta.as_stream().unwrap().content;
        assert!(
            String::from_utf8_lossy(xmp).contains("gemaPDF"),
            "el XMP debe llevar gemaPDF"
        );

        // el doc re-parsea
        let out = serialize(&mut doc).unwrap();
        assert!(Document::load_mem(&out).is_ok());
    }

    // ---- reflate_streams (re-Flate de streams mal comprimidos) ----

    /// Contenido tipo content-stream vectorial, repetitivo, >50KB comprimido
    /// incluso a nivel 1 (imita los planos de obra del corpus real).
    fn big_vector_content() -> Vec<u8> {
        let mut v = Vec::new();
        for i in 0..40_000u32 {
            v.extend_from_slice(
                format!(
                    "q 0.24 w {} {} m {} {} l S Q\n",
                    i % 595,
                    i % 841,
                    (i * 7) % 595,
                    (i * 13) % 841
                )
                .as_bytes(),
            );
        }
        v
    }

    fn zlib_level(raw: &[u8], level: u32) -> Vec<u8> {
        use flate2::{write::ZlibEncoder, Compression};
        use std::io::Write;
        let mut e = ZlibEncoder::new(Vec::new(), Compression::new(level));
        e.write_all(raw).unwrap();
        e.finish().unwrap()
    }

    #[test]
    fn reflate_shrinks_poorly_compressed_stream_losslessly() {
        let raw = big_vector_content();
        let lvl1 = zlib_level(&raw, 1);
        assert!(
            lvl1.len() > 50 * 1024,
            "fixture: nivel-1 grande ({} bytes)",
            lvl1.len()
        );

        let mut doc = Document::with_version("1.5");
        let id = doc.add_object(Stream::new(
            dictionary! { "Filter" => "FlateDecode" },
            lvl1.clone(),
        ));

        reflate_streams(&mut doc, REFLATE_MAX_RAW);

        let s = doc.get_object(id).unwrap().as_stream().unwrap();
        assert!(
            s.content.len() < lvl1.len(),
            "debe achicar: {} vs {}",
            s.content.len(),
            lvl1.len()
        );
        // lossless: infla exactamente a los mismos bytes
        assert_eq!(
            s.decompressed_content().unwrap(),
            raw,
            "el contenido decodificado no debe cambiar"
        );
        // sigue declarando FlateDecode único
        assert!(
            matches!(s.dict.get(b"Filter"), Ok(Object::Name(n)) if n == b"FlateDecode"),
            "el filtro debe seguir siendo FlateDecode"
        );
    }

    #[test]
    fn reflate_leaves_out_of_scope_streams_untouched() {
        let raw = big_vector_content();
        let lvl1 = zlib_level(&raw, 1);
        let best = zlib_level(&raw, 9);

        let mut doc = Document::with_version("1.5");
        // (a) imagen: aunque sea Flate grande y mal comprimida, es del pipeline
        // por-imagen (las preservadas deben salir byte-idénticas)
        let img_id = doc.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Image",
                "Width" => 400, "Height" => 400,
                "BitsPerComponent" => 8, "ColorSpace" => "DeviceGray",
                "Filter" => "FlateDecode",
            },
            lvl1.clone(),
        ));
        // (b) ya óptimo: re-comprimir no achica → intacto (piso por-stream)
        let best_id = doc.add_object(Stream::new(
            dictionary! { "Filter" => "FlateDecode" },
            best.clone(),
        ));

        let before: Vec<Vec<u8>> = [img_id, best_id]
            .iter()
            .map(|id| {
                doc.get_object(*id)
                    .unwrap()
                    .as_stream()
                    .unwrap()
                    .content
                    .clone()
            })
            .collect();

        reflate_streams(&mut doc, REFLATE_MAX_RAW);

        for (i, id) in [img_id, best_id].iter().enumerate() {
            let s = doc.get_object(*id).unwrap().as_stream().unwrap();
            assert_eq!(
                s.content, before[i],
                "el stream fuera de alcance #{i} debe quedar byte-idéntico"
            );
        }
    }

    #[test]
    fn reflate_shrinks_small_stream() {
        let raw = big_vector_content()[..4_000].to_vec();
        let lvl1 = zlib_level(&raw, 1);
        assert!(lvl1.len() < 10 * 1024, "fixture: stream chico");
        let mut doc = Document::with_version("1.5");
        let id = doc.add_object(Stream::new(
            dictionary! { "Filter" => "FlateDecode" },
            lvl1.clone(),
        ));
        reflate_streams(&mut doc, REFLATE_MAX_RAW);
        let s = doc.get_object(id).unwrap().as_stream().unwrap();
        assert!(s.content.len() < lvl1.len(), "el chico también achica");
        assert_eq!(s.decompressed_content().unwrap(), raw);
    }

    #[test]
    fn reflate_keeps_decode_parms_and_inflated_bytes() {
        let raw = big_vector_content();
        let lvl1 = zlib_level(&raw, 1);
        let parms = dictionary! { "Predictor" => 12, "Columns" => 4 };
        let mut doc = Document::with_version("1.5");
        let id = doc.add_object(Stream::new(
            dictionary! { "Filter" => "FlateDecode", "DecodeParms" => parms.clone() },
            lvl1.clone(),
        ));
        reflate_streams(&mut doc, REFLATE_MAX_RAW);
        let s = doc.get_object(id).unwrap().as_stream().unwrap();
        assert!(s.content.len() < lvl1.len(), "debe achicar");
        assert_eq!(
            s.dict.get(b"DecodeParms").unwrap().as_dict().unwrap(),
            &parms,
            "DecodeParms intacto"
        );
        // capa Flate (antes del predictor): mismos bytes
        use flate2::read::ZlibDecoder;
        use std::io::Read;
        let mut out = Vec::new();
        ZlibDecoder::new(s.content.as_slice())
            .read_to_end(&mut out)
            .unwrap();
        assert_eq!(out, raw);
    }

    #[test]
    fn reflate_never_grows_any_stream() {
        let raw = big_vector_content();
        let mut doc = Document::with_version("1.5");
        let mut ids = Vec::new();
        for (i, lvl) in [1u32, 6, 9].into_iter().enumerate() {
            for n in [50usize, 500, 5_000] {
                let c = zlib_level(&raw[..n.min(raw.len())], lvl);
                ids.push((
                    doc.add_object(Stream::new(
                        dictionary! { "Filter" => "FlateDecode" },
                        c.clone(),
                    )),
                    c.len(),
                    i,
                ));
            }
        }
        reflate_streams(&mut doc, REFLATE_MAX_RAW);
        for (id, before, _) in ids {
            let s = doc.get_object(id).unwrap().as_stream().unwrap();
            assert!(s.content.len() <= before, "nunca crece");
        }
    }

    #[test]
    fn reflate_ignores_garbage_zlib_without_panicking() {
        let mut doc = Document::with_version("1.5");
        let junk = vec![0xFFu8; 60 * 1024]; // no es zlib válido
        let id = doc.add_object(Stream::new(
            dictionary! { "Filter" => "FlateDecode" },
            junk.clone(),
        ));
        reflate_streams(&mut doc, REFLATE_MAX_RAW);
        let s = doc.get_object(id).unwrap().as_stream().unwrap();
        assert_eq!(s.content, junk, "zlib corrupto → intacto, sin panic");
    }

    fn pdf_with_flate_contents(raw_contents: &[Vec<u8>]) -> Vec<u8> {
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let mut page_ids = Vec::new();
        for raw in raw_contents {
            let compressed = zlib_level(raw, 1);
            assert!(
                compressed.len() > 50 * 1024,
                "fixture: el stream debe entrar al path de re-Flate"
            );
            let content_id = doc.add_object(Stream::new(
                dictionary! { "Filter" => "FlateDecode" },
                compressed,
            ));
            let page_id = doc.add_object(dictionary! {
                "Type" => "Page", "Parent" => pages_id, "Contents" => content_id,
                "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            });
            page_ids.push(page_id);
        }
        doc.objects.insert(
            pages_id,
            Object::Dictionary(dictionary! {
                "Type" => "Pages",
                "Kids" => page_ids.iter().copied().map(Object::from).collect::<Vec<_>>(),
                "Count" => page_ids.len() as i64,
            }),
        );
        let catalog_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        doc.trailer.set("Root", catalog_id);
        let mut bytes = Vec::new();
        doc.save_to(&mut bytes).unwrap();
        bytes
    }

    #[test]
    fn reflate_preserves_and_counts_stream_above_configured_limit() {
        let raw = big_vector_content();
        let compressed = zlib_level(&raw, 1);
        let mut doc = Document::with_version("1.5");
        let id = doc.add_object(Stream::new(
            dictionary! { "Filter" => "FlateDecode" },
            compressed.clone(),
        ));

        let skipped = reflate_streams(&mut doc, 1_024);

        assert_eq!(skipped, 1);
        let stream = doc.get_object(id).unwrap().as_stream().unwrap();
        assert_eq!(stream.content, compressed, "el stream debe quedar intacto");
    }

    #[test]
    fn reflate_recompresses_same_stream_below_configured_limit() {
        let raw = big_vector_content();
        let compressed = zlib_level(&raw, 1);
        let mut doc = Document::with_version("1.5");
        let id = doc.add_object(Stream::new(
            dictionary! { "Filter" => "FlateDecode" },
            compressed.clone(),
        ));

        let skipped = reflate_streams(&mut doc, raw.len() as u64);

        assert_eq!(skipped, 0);
        let stream = doc.get_object(id).unwrap().as_stream().unwrap();
        assert!(stream.content.len() < compressed.len());
        assert_eq!(stream.decompressed_content().unwrap(), raw);
    }

    #[test]
    fn max_stream_bytes_none_matches_explicit_historical_limit() {
        let input = pdf_with_flate_contents(&[big_vector_content()]);
        let with_none = crate::compress(&input, &crate::CompressOptions::default()).unwrap();
        let with_explicit = crate::compress(
            &input,
            &crate::CompressOptions {
                max_stream_bytes: Some(REFLATE_MAX_RAW),
                ..Default::default()
            },
        )
        .unwrap();

        assert_eq!(with_none.output, with_explicit.output);
        assert_eq!(with_none.report.warnings, with_explicit.report.warnings);
    }

    #[test]
    fn stream_limit_warning_summarizes_all_skips_once() {
        let first = big_vector_content();
        let mut second = first.clone();
        second.extend_from_slice(b"\n% segundo stream\n");
        let input = pdf_with_flate_contents(&[first, second]);

        let result = crate::compress(
            &input,
            &crate::CompressOptions {
                max_stream_bytes: Some(1_024),
                ..Default::default()
            },
        )
        .unwrap();

        let summaries: Vec<_> = result
            .report
            .warnings
            .iter()
            .filter_map(|warning| match warning {
                crate::Warning::StreamsSkipped { count, reason } => Some((*count, *reason)),
                _ => None,
            })
            .collect();
        assert_eq!(summaries, vec![(2, crate::LimitKind::StreamBytes)]);
    }

    #[test]
    fn dedupe_abstains_on_dictionaries_that_expand_exponentially() {
        // Siete niveles de 64 referencias: 64^7 nodos con menos de 500 objetos.
        let mut doc = Document::with_version("1.5");
        let mut next = doc.add_object(Object::Null);
        for _ in 0..7 {
            next = doc.add_object(vec![Object::Reference(next); 64]);
        }
        for name in ["A", "B"] {
            doc.add_object(Stream::new(
                dictionary! { "Subtype" => "Image", "Name" => name, "ColorSpace" => next },
                b"mismos bytes".to_vec(),
            ));
        }
        let stats = dedupe_images(&mut doc, &HashSet::new(), &HashSet::new());
        assert_eq!(stats, ImageDedupeStats::default());
    }
}
