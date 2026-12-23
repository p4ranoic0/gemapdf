//! Reconstrucción conservadora de rasters partidos en rectángulos y tiras.
//!
//! Dos recorridos por bytes: primero se valida TODO el stream y se calculan
//! las rachas; después se pintan, una a una. No se materializan millones de
//! operaciones PDF. Ningún error deja recursos u objetos a medio modificar.
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Write;

use flate2::{write::ZlibEncoder, Compression, Decompress, FlushDecompress, Status};
use lopdf::{dictionary, Dictionary, Document, Object, ObjectId, Stream};

const MIN_BYTES: usize = 256 * 1024;
const MIN_PAINTS: usize = 256;
const MAX_PIXELS: u64 = 64 * 1024 * 1024;
const MAX_RAW: u64 = 256 * 1024 * 1024;

type Result<T> = std::result::Result<T, ()>;

#[derive(Default)]
pub(crate) struct RebuildStats {
    pub(crate) images: usize,
    pub(crate) paints: usize,
    pub(crate) dpi: HashMap<ObjectId, f32>,
    /// Imágenes nuevas (sin sus SMask): escaneos por procedencia.
    pub(crate) ids: HashSet<ObjectId>,
}

#[derive(Clone, Copy)]
struct Limits {
    image: u64,
    stream: u64,
}

pub(crate) fn rebuild_banded_rasters(doc: &mut Document) -> RebuildStats {
    rebuild_with_limits(doc, None, None)
}

pub(crate) fn rebuild_with_limits(
    doc: &mut Document,
    max_image_bytes: Option<u64>,
    max_stream_bytes: Option<u64>,
) -> RebuildStats {
    let limits = Limits {
        image: max_image_bytes.unwrap_or(MAX_PIXELS * 3),
        stream: max_stream_bytes.unwrap_or(MAX_RAW).min(MAX_RAW),
    };
    let mut stats = RebuildStats::default();
    let mut contexts: BTreeMap<ObjectId, Vec<Context>> = BTreeMap::new();
    let mut blocked = HashSet::new();
    let mut gs_cache = HashMap::new();
    for page in doc.get_pages().into_values() {
        // Primero recorrer TODOS los recursos: un form compartido por una
        // página transparente tampoco puede reconstruirse desde otra página.
        let mut reachable = HashSet::new();
        let mut opaque = true;
        let context = page_resources(doc, page).and_then(|resources| {
            collect_forms(doc, &resources, &mut reachable);
            check_resources(
                doc,
                &resources,
                &mut HashSet::new(),
                &mut HashSet::new(),
                0,
                &mut opaque,
            )?;
            for id in doc.get_page_contents(page) {
                check_gs(doc, id, &resources, limits.stream, &mut gs_cache)?;
            }
            for id in &reachable {
                let form = doc
                    .get_object(*id)
                    .and_then(Object::as_stream)
                    .map_err(|_| ())?;
                // Los forms sin recursos son dependientes del llamador; si
                // contienen gs no hay contexto único que podamos demostrar.
                if !referenced_gs(doc, *id, limits.stream, &mut gs_cache)?.is_empty() {
                    let own = own_resources(doc, &form.dict)?;
                    check_gs(doc, *id, &own, limits.stream, &mut gs_cache)?;
                }
            }
            Ok(resources)
        });
        let contents = doc.get_page_contents(page);
        if let Ok(resources) = context {
            for id in contents {
                contexts.entry(id).or_default().push(Context {
                    owner: page,
                    resources: resources.clone(),
                    opaque,
                });
            }
            for id in reachable {
                if let Ok(stream) = doc.get_object(id).and_then(Object::as_stream) {
                    // Los forms sin Resources dependen del llamador. Ante esa
                    // ambigüedad no se transforman (ni se inventan recursos).
                    if let Ok(resources) = own_resources(doc, &stream.dict) {
                        contexts.entry(id).or_default().push(Context {
                            owner: id,
                            resources,
                            opaque,
                        });
                    }
                }
            }
        } else {
            blocked.extend(contents);
            blocked.extend(reachable);
        }
    }
    let mut new_images = HashSet::new();
    let mut changed_streams = Vec::new();
    for (id, mut users) in contexts {
        if blocked.contains(&id) {
            continue;
        }
        let mut valid = true;
        for user in &mut users {
            let resources = doc
                .get_object(user.owner)
                .map_err(|_| ())
                .and_then(|object| match object {
                    Object::Stream(s) => own_resources(doc, &s.dict),
                    Object::Dictionary(_) => page_resources(doc, user.owner),
                    _ => Err(()),
                });
            if let Ok(resources) = resources {
                user.resources = resources;
            } else {
                valid = false;
            }
        }
        if !valid {
            continue;
        }
        users.sort_by_key(|c| c.owner);
        users.dedup_by_key(|c| c.owner);
        if users.iter().any(|c| c.resources != users[0].resources) {
            continue;
        }
        let Ok(stream) = doc.get_object(id).and_then(Object::as_stream) else {
            continue;
        };
        let Ok(raw) = content_bytes(stream, limits.stream) else {
            continue;
        };
        if !candidate(&raw) {
            continue;
        }
        let resources = &users[0].resources;
        let Ok(runs) = detect(&raw, doc, resources, limits) else {
            continue;
        };
        if runs.is_empty() {
            continue;
        }
        let opaque = users.iter().all(|c| c.opaque);
        let Ok(prepared) = prepare(&raw, doc, resources, &runs, limits, opaque) else {
            continue;
        };
        // Reservar IDs localmente: ni siquiera max_id cambia si hay un error.
        if doc
            .max_id
            .checked_add((prepared.len() * 2) as u32)
            .is_none()
        {
            continue;
        }
        let mut next_id = doc.max_id;
        let mut pending = Vec::new();
        let mut image_ids = Vec::new();
        let mut xobjects = resource_dict(doc, resources, b"XObject").unwrap_or_default();
        let mut replacement = Vec::new();
        let mut cursor = 0;
        for (run, raster) in runs.iter().zip(prepared) {
            replacement.extend_from_slice(&raw[cursor..run.start]);
            let mut image = raster.image;
            if let Some(mask) = raster.mask {
                next_id += 1;
                let mask_id = (next_id, 0);
                pending.push((mask_id, Object::Stream(mask)));
                image.dict.set("SMask", mask_id);
            }
            next_id += 1;
            let image_id = (next_id, 0);
            pending.push((image_id, Object::Stream(image)));
            image_ids.push(image_id);
            let mut suffix = 0;
            let name = loop {
                let name = format!("GemaRb{suffix}");
                if !xobjects.has(name.as_bytes()) {
                    break name;
                }
                suffix += 1;
            };
            xobjects.set(name.clone(), image_id);
            let [x0, y0, x1, y1] = run.bounds;
            replacement.extend_from_slice(
                format!("q {} 0 0 {} {x0} {y0} cm /{name} Do Q\n", x1 - x0, y1 - y0).as_bytes(),
            );
            // Mantener las marcas y los clips sin pintura. Conservar además
            // el color final: q/Do/Q por sí solo no reproduce ese estado.
            for &(a, b) in &run.neutrals {
                replacement.extend_from_slice(&raw[a..b]);
                replacement.push(b'\n');
            }
            if let Some((a, b)) = run.color_op {
                replacement.extend_from_slice(&raw[a..b]);
                replacement.push(b'\n');
            }
            cursor = run.end;
        }
        replacement.extend_from_slice(&raw[cursor..]);
        let Ok(compressed) = deflate(&replacement) else {
            continue;
        };
        doc.max_id = next_id;
        doc.objects.extend(pending);
        new_images.extend(image_ids);
        stats.images += runs.len();
        stats.paints += runs.iter().map(|r| r.count).sum::<usize>();
        if let Ok(target) = doc.get_object_mut(id).and_then(Object::as_stream_mut) {
            target.set_plain_content(compressed);
            target.dict.set("Filter", "FlateDecode");
        }
        for user in users {
            let mut own = user.resources;
            own.set("XObject", xobjects.clone());
            if let Ok(object) = doc.get_object_mut(user.owner) {
                match object {
                    Object::Stream(s) => s.dict.set("Resources", own),
                    Object::Dictionary(d) => d.set("Resources", own),
                    _ => {}
                }
            }
        }
        // prune_objects existe, pero no elimina referencias en Resources.
        // Retirar sólo nombres que ningún stream del mismo dueño usa ya.
        changed_streams.push(id);
    }
    if !changed_streams.is_empty() {
        let shared = inheriting_forms(doc);
        for id in changed_streams {
            remove_unused_images(doc, id, &shared, limits.stream);
        }
    }
    stats.dpi = rebuilt_dpi(doc, &new_images, limits.stream);
    stats.ids = new_images;
    stats
}

#[derive(Clone)]
struct Context {
    owner: ObjectId,
    resources: Dictionary,
    /// La página no tiene ExtGState con alfa, blend ni máscara. Si no, una
    /// racha sólo se reconstruye cuando sus pinturas no se superponen: con
    /// un estado constante, cada píxel se compone una sola vez igual que la
    /// imagen que la reemplaza.
    opaque: bool,
}

fn resolve<'a>(doc: &'a Document, object: &'a Object) -> Result<&'a Object> {
    match object {
        Object::Reference(id) => doc.get_object(*id).map_err(|_| ()),
        _ => Ok(object),
    }
}

fn resource_dict(doc: &Document, resources: &Dictionary, key: &[u8]) -> Result<Dictionary> {
    match resources.get(key) {
        Ok(value) => resolve(doc, value)?.as_dict().cloned().map_err(|_| ()),
        Err(_) => Ok(Dictionary::new()),
    }
}

fn own_resources(doc: &Document, dict: &Dictionary) -> Result<Dictionary> {
    resolve(doc, dict.get(b"Resources").map_err(|_| ())?)?
        .as_dict()
        .cloned()
        .map_err(|_| ())
}

fn page_resources(doc: &Document, page: ObjectId) -> Result<Dictionary> {
    let mut id = page;
    let mut seen = HashSet::new();
    while seen.len() < 64 && seen.insert(id) {
        let dict = doc.get_dictionary(id).map_err(|_| ())?;
        if dict.has(b"Resources") {
            return own_resources(doc, dict);
        }
        match dict.get(b"Parent") {
            Ok(value) => id = value.as_reference().map_err(|_| ())?,
            Err(_) => return Ok(Dictionary::new()),
        }
    }
    Err(())
}

fn collect_forms(doc: &Document, resources: &Dictionary, forms: &mut HashSet<ObjectId>) {
    let mut pending = vec![resources.clone()];
    while let Some(resources) = pending.pop() {
        let Ok(objects) = resource_dict(doc, &resources, b"XObject") else {
            continue;
        };
        for (_, object) in &objects {
            let Ok(id) = object.as_reference() else {
                continue;
            };
            let Ok(stream) = doc.get_object(id).and_then(Object::as_stream) else {
                continue;
            };
            if stream.dict.get(b"Subtype").and_then(Object::as_name).ok() != Some(b"Form")
                || !forms.insert(id)
            {
                continue;
            }
            if let Ok(own) = own_resources(doc, &stream.dict) {
                pending.push(own);
            }
            // Sin Resources usa el del llamador, que ya está en este recorrido.
        }
    }
}

fn check_resources(
    doc: &Document,
    resources: &Dictionary,
    forms: &mut HashSet<ObjectId>,
    stack: &mut HashSet<ObjectId>,
    depth: usize,
    opaque: &mut bool,
) -> Result<()> {
    if depth > 32 {
        return Err(());
    }
    let mut valid = (|| -> Result<()> {
        let colors = resource_dict(doc, resources, b"ColorSpace")?;
        if colors.has(b"DefaultRGB") || colors.has(b"DefaultGray") {
            return Err(());
        }
        for (_, object) in &resource_dict(doc, resources, b"ExtGState")? {
            let state = resolve(doc, object)?.as_dict().map_err(|_| ())?;
            // Alfa, blend o máscara no bloquean: marcan la página como no
            // opaca y `prepare` exige entonces rachas sin superposición.
            for key in [b"CA".as_slice(), b"ca".as_slice()] {
                if let Ok(value) = state.get(key) {
                    if resolve(doc, value)?.as_float().ok() != Some(1.0) {
                        *opaque = false;
                    }
                }
            }
            for (key, normal) in [
                (b"BM".as_slice(), b"Normal".as_slice()),
                (b"SMask", b"None"),
            ] {
                if let Ok(value) = state.get(key) {
                    if resolve(doc, value)?.as_name().ok() != Some(normal) {
                        *opaque = false;
                    }
                }
            }
        }
        Ok(())
    })()
    .is_ok();
    for (_, object) in &resource_dict(doc, resources, b"XObject")? {
        let Ok(id) = object.as_reference() else {
            valid = false;
            continue;
        };
        let Ok(stream) = doc.get_object(id).and_then(Object::as_stream) else {
            valid = false;
            continue;
        };
        if stream.dict.get(b"Subtype").and_then(Object::as_name).ok() != Some(b"Form") {
            continue;
        }
        if stack.contains(&id) {
            valid = false;
            continue;
        }
        if !forms.insert(id) {
            continue;
        }
        if !stack.insert(id) {
            valid = false;
            continue;
        }
        let nested = if stream.dict.has(b"Resources") {
            own_resources(doc, &stream.dict)
        } else {
            Ok(resources.clone())
        };
        let nested_valid = nested
            .and_then(|r| check_resources(doc, &r, forms, stack, depth + 1, opaque))
            .is_ok();
        // Un /Group de transparencia no cambia el render cuando todo lo que
        // se pinta es opaco y Normal (ya exigido arriba a los ExtGState):
        // PDF24/Ghostscript lo pone en cada form despedazado (doc-RASTER).
        if !nested_valid {
            valid = false;
        }
        stack.remove(&id);
    }
    if valid {
        Ok(())
    } else {
        Err(())
    }
}

type GsCache = HashMap<ObjectId, Result<HashSet<Vec<u8>>>>;
fn referenced_gs(
    doc: &Document,
    id: ObjectId,
    cap: u64,
    cache: &mut GsCache,
) -> Result<HashSet<Vec<u8>>> {
    cache
        .entry(id)
        .or_insert_with(|| {
            let stream = doc
                .get_object(id)
                .and_then(Object::as_stream)
                .map_err(|_| ())?;
            let raw = content_bytes(stream, cap)?;
            let mut used = HashSet::new();
            if !raw.windows(2).any(|w| w == b"gs") {
                return Ok(used);
            }
            let mut lex = Lexer { raw: &raw, pos: 0 };
            while let Some(op) = lex.operation()? {
                if op.code == b"gs" {
                    op.count(1)?;
                    used.insert(name(op.args[0])?);
                } else if op.code == b"BI" {
                    inline_image(
                        &mut lex,
                        Limits {
                            image: MAX_PIXELS * 3,
                            stream: cap,
                        },
                    )?;
                }
            }
            Ok(used)
        })
        .clone()
}
fn check_gs(
    doc: &Document,
    id: ObjectId,
    resources: &Dictionary,
    cap: u64,
    cache: &mut GsCache,
) -> Result<()> {
    let names = referenced_gs(doc, id, cap, cache)?;
    if names.is_empty() {
        return Ok(());
    }
    let states = resource_dict(doc, resources, b"ExtGState")?;
    for name in names {
        resolve(doc, states.get(&name).map_err(|_| ())?)?
            .as_dict()
            .map_err(|_| ())?;
    }
    Ok(())
}

fn deflate(raw: &[u8]) -> Result<Vec<u8>> {
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::best());
    enc.write_all(raw).map_err(|_| ())?;
    enc.finish().map_err(|_| ())
}

fn inflate(data: &[u8], cap: u64) -> Result<(Vec<u8>, usize)> {
    let mut decoder = Decompress::new(true);
    let mut raw = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let (before_in, before_out) = (decoder.total_in(), decoder.total_out());
        let available = (cap.saturating_add(1) - before_out).min(chunk.len() as u64) as usize;
        let status = decoder
            .decompress(
                &data[before_in as usize..],
                &mut chunk[..available],
                FlushDecompress::None,
            )
            .map_err(|_| ())?;
        let produced = (decoder.total_out() - before_out) as usize;
        raw.extend_from_slice(&chunk[..produced]);
        if raw.len() as u64 > cap {
            return Err(());
        }
        if status == Status::StreamEnd {
            return Ok((raw, decoder.total_in() as usize));
        }
        if before_in == decoder.total_in() && before_out == decoder.total_out() {
            return Err(());
        }
    }
}

fn content_bytes(stream: &Stream, cap: u64) -> Result<Vec<u8>> {
    if stream.dict.has(b"DecodeParms") {
        return Err(());
    }
    match stream.dict.get(b"Filter") {
        Err(_) if stream.content.len() as u64 <= cap => Ok(stream.content.clone()),
        Ok(Object::Name(n)) if n == b"FlateDecode" => {
            let (raw, used) = inflate(&stream.content, cap)?;
            if used != stream.content.len() {
                return Err(());
            }
            Ok(raw)
        }
        _ => Err(()),
    }
}

fn candidate(raw: &[u8]) -> bool {
    raw.len() >= MIN_BYTES
        && raw
            .windows(2)
            .filter(|w| matches!(*w, b"re" | b"BI" | b"Do"))
            .take(MIN_PAINTS)
            .count()
            >= MIN_PAINTS
}

fn ws(b: u8) -> bool {
    matches!(b, 0 | 9 | 10 | 12 | 13 | 32)
}
fn delim(b: u8) -> bool {
    matches!(
        b,
        b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
    )
}
fn number(bytes: &[u8]) -> Result<f64> {
    let mut rest = bytes;
    if matches!(rest.first(), Some(b'+' | b'-')) {
        rest = &rest[1..];
    }
    let mut dots = 0;
    let mut digits = 0;
    for b in rest {
        if *b == b'.' {
            dots += 1;
        } else if b.is_ascii_digit() {
            digits += 1;
        } else {
            return Err(());
        }
    }
    if dots > 1 || digits == 0 {
        return Err(());
    }
    let n: f64 = std::str::from_utf8(bytes)
        .map_err(|_| ())?
        .parse()
        .map_err(|_| ())?;
    if !n.is_finite() {
        return Err(());
    }
    Ok(n)
}
fn integer(bytes: &[u8]) -> Result<i32> {
    let n = number(bytes)?;
    if (n - n.round()).abs() > 1e-3 || n.abs() > 100_000_000.0 {
        return Err(());
    }
    Ok(n.round() as i32)
}
fn name(bytes: &[u8]) -> Result<Vec<u8>> {
    if bytes.first() != Some(&b'/') {
        return Err(());
    }
    let mut out = Vec::new();
    let mut i = 1;
    while i < bytes.len() {
        if bytes[i] == b'#' {
            let pair = bytes.get(i + 1..i + 3).ok_or(())?;
            out.push(
                u8::from_str_radix(std::str::from_utf8(pair).map_err(|_| ())?, 16)
                    .map_err(|_| ())?,
            );
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Ok(out)
}

#[derive(Clone)]
struct Lexer<'a> {
    raw: &'a [u8],
    pos: usize,
}
impl<'a> Lexer<'a> {
    fn skip(&mut self) {
        loop {
            while self.raw.get(self.pos).is_some_and(|b| ws(*b)) {
                self.pos += 1;
            }
            if self.raw.get(self.pos) != Some(&b'%') {
                break;
            }
            while self
                .raw
                .get(self.pos)
                .is_some_and(|b| !matches!(b, b'\n' | b'\r'))
            {
                self.pos += 1;
            }
        }
    }
    fn token(&mut self, depth: usize) -> Result<Option<&'a [u8]>> {
        if depth > 32 {
            return Err(());
        }
        self.skip();
        let start = self.pos;
        let Some(&b) = self.raw.get(start) else {
            return Ok(None);
        };
        self.pos += 1;
        match b {
            b'(' => {
                let mut nesting = 1;
                while nesting > 0 {
                    let c = *self.raw.get(self.pos).ok_or(())?;
                    self.pos += 1;
                    match c {
                        b'\\' => {
                            self.raw.get(self.pos).ok_or(())?;
                            self.pos += 1;
                        }
                        b'(' => nesting += 1,
                        b')' => nesting -= 1,
                        _ => {}
                    }
                }
            }
            b'<' if self.raw.get(self.pos) != Some(&b'<') => loop {
                let c = *self.raw.get(self.pos).ok_or(())?;
                self.pos += 1;
                if c == b'>' {
                    break;
                }
                if !ws(c) && !c.is_ascii_hexdigit() {
                    return Err(());
                }
            },
            b'<' | b'[' => {
                let dict = b == b'<';
                if dict {
                    self.pos += 1;
                }
                loop {
                    self.skip();
                    if (dict && self.raw.get(self.pos..self.pos + 2) == Some(b">>"))
                        || (!dict && self.raw.get(self.pos) == Some(&b']'))
                    {
                        self.pos += if dict { 2 } else { 1 };
                        break;
                    }
                    let key = self.token(depth + 1)?.ok_or(())?;
                    if dict {
                        name(key)?;
                        let value = self.token(depth + 1)?.ok_or(())?;
                        if !operand(value) {
                            return Err(());
                        }
                    } else if !operand(key) {
                        return Err(());
                    }
                }
            }
            b')' | b'>' | b']' | b'{' | b'}' => return Err(()),
            _ => {
                while self
                    .raw
                    .get(self.pos)
                    .is_some_and(|b| !ws(*b) && !delim(*b))
                {
                    self.pos += 1;
                }
                if b == b'/' {
                    name(&self.raw[start..self.pos])?;
                }
            }
        }
        Ok(Some(&self.raw[start..self.pos]))
    }
    fn operation(&mut self) -> Result<Option<Op<'a>>> {
        self.skip();
        let start = self.pos;
        let mut args = [b"".as_slice(); 8];
        let mut len = 0;
        while let Some(token) = self.token(0)? {
            if operand(token) {
                if len == args.len() {
                    return Err(());
                }
                args[len] = token;
                len += 1;
            } else {
                return Ok(Some(Op {
                    start,
                    end: self.pos,
                    code: token,
                    args,
                    len,
                }));
            }
        }
        if len != 0 {
            return Err(());
        }
        Ok(None)
    }
}
fn operand(token: &[u8]) -> bool {
    matches!(token.first(), Some(b'/' | b'(' | b'<' | b'['))
        || matches!(token, b"true" | b"false" | b"null")
        || number(token).is_ok()
}
#[derive(Clone, Copy)]
struct Op<'a> {
    start: usize,
    end: usize,
    code: &'a [u8],
    args: [&'a [u8]; 8],
    len: usize,
}
impl Op<'_> {
    fn count(&self, n: usize) -> Result<()> {
        if self.len == n {
            Ok(())
        } else {
            Err(())
        }
    }
}

// Parser de objetos acotado, sólo para el pequeño encabezado BI/DecodeParms.
fn header_object(token: &[u8], depth: usize) -> Result<Object> {
    if depth > 16 || token.len() > 16 * 1024 {
        return Err(());
    }
    if token.starts_with(b"/") {
        return Ok(Object::Name(name(token)?));
    }
    if token.starts_with(b"<<") {
        let mut lex = Lexer {
            raw: &token[2..token.len() - 2],
            pos: 0,
        };
        let mut dict = Dictionary::new();
        while let Some(key) = lex.token(0)? {
            let key = name(key)?;
            if dict.has(&key) {
                return Err(());
            }
            let value = header_object(lex.token(0)?.ok_or(())?, depth + 1)?;
            dict.set(key, value);
        }
        return Ok(Object::Dictionary(dict));
    }
    Ok(Object::Integer(integer(token)? as i64))
}

struct Strip {
    bounds: [i32; 4],
    width: usize,
    height: usize,
    channels: usize,
    flipped: bool,
    pixels: Vec<u8>,
}
fn image_info(dict: &Dictionary, limits: Limits) -> Result<(usize, usize, usize, bool, i64)> {
    // Lista cerrada: evita reinterpretar Decode/Intent/mascaras/alternativas.
    for (key, _) in dict {
        if !matches!(
            key.as_slice(),
            b"Type"
                | b"Subtype"
                | b"Length"
                | b"Width"
                | b"Height"
                | b"BitsPerComponent"
                | b"ColorSpace"
                | b"Filter"
                | b"DecodeParms"
        ) {
            return Err(());
        }
    }
    let w = dict
        .get(b"Width")
        .and_then(Object::as_i64)
        .map_err(|_| ())?;
    let h = dict
        .get(b"Height")
        .and_then(Object::as_i64)
        .map_err(|_| ())?;
    if w <= 0 || h <= 0 || w > 100_000_000 || h > 100_000_000 {
        return Err(());
    }
    let channels = match dict
        .get(b"ColorSpace")
        .and_then(Object::as_name)
        .map_err(|_| ())?
    {
        b"DeviceRGB" | b"RGB" => 3,
        b"DeviceGray" | b"G" => 1,
        _ => return Err(()),
    };
    if dict
        .get(b"BitsPerComponent")
        .and_then(Object::as_i64)
        .map_err(|_| ())?
        != 8
    {
        return Err(());
    }
    if w as u64 * h as u64 > MAX_PIXELS || w as u64 * h as u64 * channels as u64 > limits.image {
        return Err(());
    }
    let flate = match dict.get(b"Filter") {
        Err(_) => false,
        Ok(Object::Name(n)) if matches!(n.as_slice(), b"FlateDecode" | b"Fl") => true,
        _ => return Err(()),
    };
    let mut predictor = 1;
    if let Ok(value) = dict.get(b"DecodeParms") {
        let p = value.as_dict().map_err(|_| ())?;
        if !flate {
            return Err(());
        }
        for (key, _) in p {
            if !matches!(
                key.as_slice(),
                b"Predictor" | b"Columns" | b"Colors" | b"BitsPerComponent"
            ) {
                return Err(());
            }
        }
        let int = |k: &[u8], default| -> Result<i64> {
            p.get(k).map_or(Ok(default), |v| v.as_i64().map_err(|_| ()))
        };
        predictor = int(b"Predictor", 1)?;
        if !matches!(predictor, 1 | 10..=15)
            || int(b"Columns", 1)? != w
            || int(b"Colors", 1)? != channels as i64
            || int(b"BitsPerComponent", 8)? != 8
        {
            return Err(());
        }
    }
    Ok((w as usize, h as usize, channels, flate, predictor))
}
fn pixels(
    dict: &Dictionary,
    data: &[u8],
    inline: bool,
    limits: Limits,
) -> Result<(Vec<u8>, usize)> {
    let (w, h, channels, flate, predictor) = image_info(dict, limits)?;
    let row = w * channels;
    let size = (row + usize::from(predictor >= 10))
        .checked_mul(h)
        .ok_or(())?;
    let (encoded, used) = if flate {
        inflate(data, size as u64)?
    } else {
        (data.get(..size).ok_or(())?.to_vec(), size)
    };
    if encoded.len() != size || (!inline && used != data.len()) {
        return Err(());
    }
    if predictor == 1 {
        return Ok((encoded, used));
    }
    let mut out = vec![0u8; row * h];
    for y in 0..h {
        let filter = encoded[y * (row + 1)];
        if filter > 4 {
            return Err(());
        }
        for x in 0..row {
            let i = y * row + x;
            let a = if x >= channels { out[i - channels] } else { 0 };
            let b = if y > 0 { out[i - row] } else { 0 };
            let c = if y > 0 && x >= channels {
                out[i - row - channels]
            } else {
                0
            };
            let pred = match filter {
                0 => 0,
                1 => a,
                2 => b,
                3 => ((a as u16 + b as u16) / 2) as u8,
                _ => {
                    let p = a as i32 + b as i32 - c as i32;
                    let (pa, pb, pc) = (
                        (p - a as i32).abs(),
                        (p - b as i32).abs(),
                        (p - c as i32).abs(),
                    );
                    if pa <= pb && pa <= pc {
                        a
                    } else if pb <= pc {
                        b
                    } else {
                        c
                    }
                }
            };
            out[i] = encoded[y * (row + 1) + 1 + x].wrapping_add(pred);
        }
    }
    Ok((out, used))
}
fn inline_image(lex: &mut Lexer<'_>, limits: Limits) -> Result<(Dictionary, Vec<u8>)> {
    let begin = lex.pos;
    let mut dict = Dictionary::new();
    loop {
        if lex.pos - begin > 16 * 1024 {
            return Err(());
        }
        let token = lex.token(0)?.ok_or(())?;
        if token == b"ID" {
            break;
        }
        let key = name(token)?;
        let key: &[u8] = match key.as_slice() {
            b"W" => b"Width",
            b"H" => b"Height",
            b"BPC" => b"BitsPerComponent",
            b"CS" => b"ColorSpace",
            b"F" => b"Filter",
            b"DP" => b"DecodeParms",
            _ => &key,
        };
        if dict.has(key) {
            return Err(());
        }
        let value = header_object(lex.token(0)?.ok_or(())?, 0)?;
        dict.set(key, value);
    }
    let separator = *lex.raw.get(lex.pos).ok_or(())?;
    if !ws(separator) {
        return Err(());
    }
    lex.pos += 1;
    if separator == b'\r' && lex.raw.get(lex.pos) == Some(&b'\n') {
        lex.pos += 1;
    }
    // Longitud exacta para raw; final del flujo zlib para Flate. Un " EI "
    // dentro del binario nunca decide dónde termina la imagen.
    let (data, used) = pixels(&dict, &lex.raw[lex.pos..], true, limits)?;
    lex.pos += used;
    if !lex.raw.get(lex.pos).is_some_and(|b| ws(*b)) {
        return Err(());
    }
    if lex.token(0)? != Some(b"EI") {
        return Err(());
    }
    Ok((dict, data))
}
fn strip(
    lex: &mut Lexer<'_>,
    doc: &Document,
    resources: &Dictionary,
    limits: Limits,
) -> Result<Option<Strip>> {
    let mut probe = lex.clone();
    let Some(cm) = probe.operation()? else {
        return Ok(None);
    };
    if cm.code != b"cm" {
        return Ok(None);
    }
    cm.count(6)?;
    let Some(paint) = probe.operation()? else {
        return Err(());
    };
    if !matches!(paint.code, b"BI" | b"Do") {
        return Ok(None);
    }
    // Lo que no cumple las condiciones de tira no es error: queda como
    // contenido normal (el `walk` lo recorre y corta la racha).
    Ok(strip_parts(probe, cm, paint, doc, resources, limits)
        .ok()
        .map(|(strip, end)| {
            lex.pos = end;
            strip
        }))
}
fn strip_parts<'a>(
    mut probe: Lexer<'a>,
    cm: Op<'a>,
    paint: Op<'a>,
    doc: &Document,
    resources: &Dictionary,
    limits: Limits,
) -> Result<(Strip, usize)> {
    let mut matrix = [0i32; 6];
    for (index, value) in matrix.iter_mut().enumerate() {
        *value = integer(cm.args[index])?;
    }
    if matrix[1] != 0 || matrix[2] != 0 {
        return Err(());
    }
    let (dict, data) = if paint.code == b"BI" {
        paint.count(0)?;
        inline_image(&mut probe, limits)?
    } else {
        paint.count(1)?;
        let names = resolve(doc, resources.get(b"XObject").map_err(|_| ())?)?
            .as_dict()
            .map_err(|_| ())?;
        let image = resolve(doc, names.get(&name(paint.args[0])?).map_err(|_| ())?)?
            .as_stream()
            .map_err(|_| ())?;
        if image.dict.get(b"Subtype").and_then(Object::as_name).ok() != Some(b"Image") {
            return Err(());
        }
        (
            image.dict.clone(),
            pixels(&image.dict, &image.content, false, limits)?.0,
        )
    };
    let (w, h, channels, _, _) = image_info(&dict, limits)?;
    if matrix[0] != w as i32 || matrix[3].unsigned_abs() != h as u32 {
        return Err(());
    }
    let q = probe.operation()?.ok_or(())?;
    q.count(0)?;
    if q.code != b"Q" {
        return Err(());
    }
    let (x, y, d) = (matrix[4], matrix[5], matrix[3]);
    Ok((
        Strip {
            bounds: [x, y.min(y + d), x + w as i32, y.max(y + d)],
            width: w,
            height: h,
            channels,
            flipped: d < 0,
            pixels: data,
        },
        probe.pos,
    ))
}

#[derive(Clone, Copy)]
struct Color {
    rgb: [u8; 3],
    gray: bool,
    op: (usize, usize),
}
struct Run {
    start: usize,
    end: usize,
    count: usize,
    /// Pinturas de un píxel de grosor (o tiras de imagen).
    thin: usize,
    color: Option<[u8; 3]>,
    /// Hay tiras de imagen o más de un color.
    varied: bool,
    bounds: [i32; 4],
    gray: bool,
    color_op: Option<(usize, usize)>,
    neutrals: Vec<(usize, usize)>,
}
struct Paint {
    start: usize,
    end: usize,
    bounds: [i32; 4],
    color: Option<Color>,
    strip: Option<Strip>,
}
impl Run {
    /// Un escaneo despedazado pinta píxeles sueltos o rachas de un píxel de
    /// ancho, en varios tonos. Un QR o un mapa de calor pinta módulos de
    /// varias unidades o un solo color: queda vectorial.
    fn is_scan(&self) -> bool {
        self.count >= MIN_PAINTS && self.varied && self.thin * 2 >= self.count
    }
}
impl Paint {
    fn gray(&self) -> bool {
        self.color.map_or_else(
            || {
                self.strip.as_ref().is_some_and(|s| {
                    s.channels == 1
                        || s.pixels
                            .chunks_exact(3)
                            .all(|rgb| rgb[0] == rgb[1] && rgb[1] == rgb[2])
                })
            },
            |c| c.gray,
        )
    }
}

enum Boundary {
    Split,
    Neutral((usize, usize)),
    Color((usize, usize)),
}

// El visitante sirve tanto a detección como a pintura, sin retener las ops.
fn walk(
    raw: &[u8],
    doc: &Document,
    resources: &Dictionary,
    limits: Limits,
    // `dyn`: una sola copia de `walk` en el wasm para `detect` y `prepare`.
    paint: &mut dyn FnMut(Paint) -> Result<()>,
    boundary: &mut dyn FnMut(Boundary) -> Result<()>,
) -> Result<()> {
    let mut lex = Lexer { raw, pos: 0 };
    let mut color: Option<Color> = None;
    let mut colors = Vec::new();
    let mut marks = 0usize;
    while let Some(op) = lex.operation()? {
        match op.code {
            b"rg" | b"g" => {
                op.count(if op.code == b"g" { 1 } else { 3 })?;
                let mut rgb = [0; 3];
                for (i, v) in rgb.iter_mut().enumerate() {
                    let n = number(op.args[if op.len == 1 { 0 } else { i }])?;
                    if !(0.0..=1.0).contains(&n) {
                        return Err(());
                    }
                    *v = (n * 255.0).round() as u8;
                }
                color = Some(Color {
                    rgb,
                    gray: rgb[0] == rgb[1] && rgb[1] == rgb[2],
                    op: (op.start, op.end),
                });
                boundary(Boundary::Color((op.start, op.end)))?;
            }
            b"re" => {
                op.count(4)?;
                for t in &op.args[..4] {
                    number(t)?;
                }
                // `re` sin `f`/`f*` detrás (clip, trazo, trayecto que sigue):
                // contenido normal; el operador siguiente se procesa aparte.
                let mut peek = lex.clone();
                let fill = match peek.operation()? {
                    Some(f) if matches!(f.code, b"f" | b"f*") && f.len == 0 => f,
                    _ => {
                        boundary(Boundary::Split)?;
                        continue;
                    }
                };
                lex = peek;
                let grid = (
                    integer(op.args[0]),
                    integer(op.args[1]),
                    integer(op.args[2]),
                    integer(op.args[3]),
                );
                let (Ok(x), Ok(y), Ok(w), Ok(h)) = grid else {
                    // Relleno fuera de la grilla (p. ej. el fondo de página
                    // que abre cada form): pintura normal que corta la racha.
                    boundary(Boundary::Split)?;
                    continue;
                };
                let Some(known) = color.filter(|_| w > 0 && h > 0) else {
                    boundary(Boundary::Split)?;
                    continue;
                };
                paint(Paint {
                    start: op.start,
                    end: fill.end,
                    bounds: [x, y, x + w, y + h],
                    color: Some(known),
                    strip: None,
                })?;
            }
            b"q" => {
                op.count(0)?;
                if let Some(image) = strip(&mut lex, doc, resources, limits)? {
                    paint(Paint {
                        start: op.start,
                        end: lex.pos,
                        bounds: image.bounds,
                        color: None,
                        strip: Some(image),
                    })?;
                } else if let Some(end) = empty_clip(&lex)? {
                    lex.pos = end;
                    boundary(Boundary::Neutral((op.start, end)))?;
                } else {
                    boundary(Boundary::Split)?;
                    if colors.len() >= 64 {
                        return Err(());
                    }
                    colors.push(color);
                }
            }
            b"Q" => {
                op.count(0)?;
                boundary(Boundary::Split)?;
                color = colors.pop().ok_or(())?;
            }
            b"cm" => {
                op.count(6)?;
                for t in &op.args[..6] {
                    number(t)?;
                }
                boundary(Boundary::Split)?;
            }
            b"gs" => {
                // Cambia el estado gráfico: corta la racha. Las rachas no
                // contienen `gs`, así que cada una se pinta con un estado
                // constante (y con superposición sólo si es opaco).
                op.count(1)?;
                name(op.args[0])?;
                boundary(Boundary::Split)?;
            }
            b"BMC" | b"BDC" => {
                op.count(if op.code == b"BMC" { 1 } else { 2 })?;
                name(op.args[0])?;
                marks += 1;
                boundary(Boundary::Neutral((op.start, op.end)))?;
            }
            b"EMC" => {
                op.count(0)?;
                marks = marks.checked_sub(1).ok_or(())?;
                boundary(Boundary::Neutral((op.start, op.end)))?;
            }
            b"BI" => {
                // Imagen inline que no es tira: contenido normal.
                op.count(0)?;
                inline_image(&mut lex, limits)?;
                boundary(Boundary::Split)?;
            }
            _ => {
                // Cualquier otro operador es contenido normal que corta la
                // racha. Los que cambian el espacio o el color de relleno por
                // una vía que no seguimos dejan el color desconocido.
                if matches!(op.code, b"k" | b"cs" | b"sc" | b"scn") {
                    color = None;
                }
                boundary(Boundary::Split)?;
            }
        }
    }
    if !colors.is_empty() || marks != 0 {
        return Err(());
    }
    boundary(Boundary::Split)
}
fn empty_clip(lex: &Lexer<'_>) -> Result<Option<usize>> {
    // `q <trayecto> W|W* n Q` sin pintura: no cambia nada fuera del q/Q.
    // El trayecto puede ser `re` o `m`/`l`/`c`/`v`/`y`/`h` (doc-RASTER usa
    // ambos).
    let mut p = lex.clone();
    let mut segments = 0usize;
    loop {
        let Some(op) = p.operation()? else {
            return Ok(None);
        };
        let arity = match op.code {
            b"re" => 4,
            b"m" | b"l" => 2,
            b"c" => 6,
            b"v" | b"y" => 4,
            b"h" => 0,
            b"W" | b"W*" if segments > 0 && op.len == 0 => break,
            _ => return Ok(None),
        };
        if op.count(arity).is_err() || op.args[..arity].iter().any(|a| number(a).is_err()) {
            return Ok(None);
        }
        segments += 1;
        if segments > 4096 {
            return Ok(None);
        }
    }
    for allowed in [b"n".as_slice(), b"Q"] {
        match p.operation()? {
            Some(op) if op.code == allowed && op.len == 0 => {}
            _ => return Ok(None),
        }
    }
    Ok(Some(p.pos))
}
fn dimensions(bounds: [i32; 4], gray: bool, limits: Limits) -> Result<(usize, usize)> {
    let w = (bounds[2] as i64 - bounds[0] as i64) as u64;
    let h = (bounds[3] as i64 - bounds[1] as i64) as u64;
    let area = w.checked_mul(h).ok_or(())?;
    if area > MAX_PIXELS || area.checked_mul(if gray { 1 } else { 3 }).ok_or(())? > limits.image {
        return Err(());
    }
    Ok((w as usize, h as usize))
}
fn detect(raw: &[u8], doc: &Document, resources: &Dictionary, limits: Limits) -> Result<Vec<Run>> {
    use std::cell::RefCell;
    let current: RefCell<Option<Run>> = RefCell::new(None);
    let mut runs = Vec::new();
    walk(
        raw,
        doc,
        resources,
        limits,
        &mut |p| {
            let mut current = current.borrow_mut();
            let r = current.get_or_insert_with(|| Run {
                start: p.start,
                end: p.end,
                count: 0,
                thin: 0,
                color: p.color.map(|c| c.rgb),
                varied: false,
                bounds: p.bounds,
                gray: true,
                color_op: None,
                neutrals: Vec::new(),
            });
            r.end = p.end;
            r.count += 1;
            let (w, h) = (p.bounds[2] - p.bounds[0], p.bounds[3] - p.bounds[1]);
            r.thin += usize::from(p.strip.is_some() || w == 1 || h == 1);
            r.varied |= p.strip.is_some() || p.color.map(|c| c.rgb) != r.color;
            r.gray &= p.gray();
            r.bounds = [
                r.bounds[0].min(p.bounds[0]),
                r.bounds[1].min(p.bounds[1]),
                r.bounds[2].max(p.bounds[2]),
                r.bounds[3].max(p.bounds[3]),
            ];
            if let Some(color) = p.color {
                r.color_op = Some(color.op);
            }
            dimensions(r.bounds, r.gray, limits)?;
            Ok(())
        },
        &mut |event| {
            match event {
                Boundary::Neutral(span) => {
                    if let Some(r) = current.borrow_mut().as_mut() {
                        r.neutrals.push(span);
                        r.end = span.1;
                    }
                }
                Boundary::Color(span) => {
                    if let Some(r) = current.borrow_mut().as_mut() {
                        r.color_op = Some(span);
                    }
                }
                Boundary::Split => {
                    if let Some(r) = current.borrow_mut().take() {
                        if r.is_scan() {
                            runs.push(r);
                        }
                    }
                }
            }
            Ok(())
        },
    )?;
    Ok(runs)
}

struct Raster {
    image: Stream,
    mask: Option<Stream>,
}
fn image_stream(w: usize, h: usize, gray: bool, data: &[u8]) -> Result<Stream> {
    Ok(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Image", "Width" => w as i64, "Height" => h as i64,
            "ColorSpace" => if gray { "DeviceGray" } else { "DeviceRGB" },
            "BitsPerComponent" => 8, "Filter" => "FlateDecode",
        },
        deflate(data)?,
    ))
}
fn prepare(
    raw: &[u8],
    doc: &Document,
    resources: &Dictionary,
    runs: &[Run],
    limits: Limits,
    opaque: bool,
) -> Result<Vec<Raster>> {
    let mut result = Vec::new();
    let mut index = 0;
    let mut active: Option<(Vec<u8>, Vec<u8>)> = None;
    walk(
        raw,
        doc,
        resources,
        limits,
        &mut |p| {
            while index < runs.len() && p.start > runs[index].end {
                if let Some((bitmap, mask)) = active.take() {
                    result.push(finish_raster(&runs[index], limits, &bitmap, &mask)?);
                }
                index += 1;
            }
            let Some(run) = runs.get(index) else {
                return Ok(());
            };
            if p.start < run.start || p.end > run.end {
                return Ok(());
            }
            let (w, h) = dimensions(run.bounds, run.gray, limits)?;
            let channels = if run.gray { 1 } else { 3 };
            let (bitmap, mask) =
                active.get_or_insert_with(|| (vec![0; w * h * channels], vec![0; w * h]));
            let x0 = (p.bounds[0] - run.bounds[0]) as usize;
            let y0 = (run.bounds[3] - p.bounds[3]) as usize;
            let pw = (p.bounds[2] - p.bounds[0]) as usize;
            let ph = (p.bounds[3] - p.bounds[1]) as usize;
            for row in 0..ph {
                for col in 0..pw {
                    let dest = (y0 + row) * w + x0 + col;
                    let rgb = if let Some(c) = p.color {
                        c.rgb
                    } else {
                        let s = p.strip.as_ref().ok_or(())?;
                        let srcrow = if s.flipped { s.height - 1 - row } else { row };
                        let at = (srcrow * s.width + col) * s.channels;
                        if s.channels == 1 {
                            [s.pixels[at]; 3]
                        } else {
                            [s.pixels[at], s.pixels[at + 1], s.pixels[at + 2]]
                        }
                    };
                    if !opaque && mask[dest] != 0 {
                        return Err(());
                    }
                    bitmap[dest * channels..(dest + 1) * channels]
                        .copy_from_slice(&rgb[..channels]);
                    mask[dest] = 255;
                }
            }
            Ok(())
        },
        &mut |_| Ok(()),
    )?;
    if let Some((bitmap, mask)) = active {
        result.push(finish_raster(&runs[index], limits, &bitmap, &mask)?);
    }
    if result.len() != runs.len() {
        return Err(());
    }
    Ok(result)
}
fn finish_raster(run: &Run, limits: Limits, bitmap: &[u8], mask: &[u8]) -> Result<Raster> {
    let (w, h) = dimensions(run.bounds, run.gray, limits)?;
    Ok(Raster {
        image: image_stream(w, h, run.gray, bitmap)?,
        mask: if mask.contains(&0) {
            Some(image_stream(w, h, true, mask)?)
        } else {
            None
        },
    })
}

fn used_names(raw: &[u8]) -> Result<HashSet<Vec<u8>>> {
    let mut lex = Lexer { raw, pos: 0 };
    let mut names = HashSet::new();
    while let Some(op) = lex.operation()? {
        if op.code == b"Do" {
            op.count(1)?;
            names.insert(name(op.args[0])?);
        } else if op.code == b"BI" {
            inline_image(
                &mut lex,
                Limits {
                    image: MAX_PIXELS * 3,
                    stream: MAX_RAW,
                },
            )?;
        }
    }
    Ok(names)
}
/// Forms sin `/Resources` propios: resuelven nombres en los del llamador,
/// así que pueden usar los de cualquier dueño.
fn inheriting_forms(doc: &Document) -> Vec<ObjectId> {
    doc.objects
        .iter()
        .filter_map(|(&id, o)| {
            let s = o.as_stream().ok()?;
            (s.dict.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Form")
                && !s.dict.has(b"Resources"))
            .then_some(id)
        })
        .collect()
}
/// Nombres que pueden resolverse en los recursos de un dueño: los de sus
/// propios contenidos y los de los forms que heredan recursos.
fn owner_used_names(doc: &Document, streams: &[ObjectId], cap: u64) -> Result<HashSet<Vec<u8>>> {
    let mut names = HashSet::new();
    for &id in streams {
        let stream = doc
            .get_object(id)
            .and_then(Object::as_stream)
            .map_err(|_| ())?;
        names.extend(used_names(&content_bytes(stream, cap)?)?);
    }
    Ok(names)
}
fn remove_unused_images(doc: &mut Document, changed: ObjectId, shared: &[ObjectId], cap: u64) {
    // Un dueño puede tener varios Contents. Comprobarlos juntos antes de
    // retirar nombres; los diccionarios se clonan, nunca se edita el compartido.
    let owners: Vec<_> = doc
        .objects
        .iter()
        .filter_map(|(&id, obj)| match obj {
            Object::Stream(_) if id == changed => Some((id, vec![id])),
            Object::Dictionary(d)
                if d.get(b"Type").and_then(Object::as_name).ok() == Some(b"Page") =>
            {
                // También las páginas que llegan al stream cambiado por un
                // form: un form puede resolver nombres en los recursos de la
                // página (doc-RASTER pone ahí las tiras). Cuentan todos los
                // contenidos y forms alcanzables desde la página.
                let mut streams = doc.get_page_contents(id);
                let mut reachable = HashSet::new();
                if let Ok(resources) = page_resources(doc, id) {
                    collect_forms(doc, &resources, &mut reachable);
                }
                let hit = streams.contains(&changed) || reachable.contains(&changed);
                streams.extend(reachable);
                hit.then_some((id, streams))
            }
            _ => None,
        })
        .collect();
    for (owner, mut streams) in owners {
        streams.extend_from_slice(shared);
        // Si algún contenido no se puede leer, no se sabe qué usa: no tocar.
        let Ok(used) = owner_used_names(doc, &streams, cap) else {
            continue;
        };
        let dict = match doc.get_object(owner) {
            Ok(Object::Stream(s)) => &s.dict,
            Ok(Object::Dictionary(d)) => d,
            _ => continue,
        };
        let Ok(mut resources) = own_resources(doc, dict) else {
            continue;
        };
        let Ok(mut xobjects) = resource_dict(doc, &resources, b"XObject") else {
            continue;
        };
        let unused: Vec<_> = xobjects
            .iter()
            .filter_map(|(name, obj)| {
                let image = resolve(doc, obj).ok()?.as_stream().ok()?;
                (!used.contains(name)
                    && image.dict.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Image"))
                .then(|| name.clone())
            })
            .collect();
        for name in unused {
            xobjects.remove(&name);
        }
        resources.set("XObject", xobjects);
        match doc.get_object_mut(owner) {
            Ok(Object::Stream(s)) => s.dict.set("Resources", resources),
            Ok(Object::Dictionary(d)) => d.set("Resources", resources),
            _ => {}
        }
    }
}

// document_geometry todavía sólo conoce imágenes de página. Completar el
// mapa exclusivamente para las imágenes nuevas, atravesando matrices de forms.
type Matrix = [f64; 6];
fn multiply(a: Matrix, b: Matrix) -> Matrix {
    [
        a[0] * b[0] + a[1] * b[2],
        a[0] * b[1] + a[1] * b[3],
        a[2] * b[0] + a[3] * b[2],
        a[2] * b[1] + a[3] * b[3],
        a[4] * b[0] + a[5] * b[2] + b[4],
        a[4] * b[1] + a[5] * b[3] + b[5],
    ]
}
/// Suma al mapa los usos dentro de forms de las imágenes que la página también
/// pinta: `document_geometry` no entra en forms y tomaría sólo el uso de fuera.
/// Si el recorrido falla no se sabe cuál es el uso grande, así que la imagen
/// queda sin DPI y no se reduce.
pub(crate) fn include_form_uses(
    doc: &Document,
    dpi: &mut HashMap<ObjectId, f32>,
    max_stream_bytes: Option<u64>,
) {
    let mut shared = HashSet::new();
    for object in doc.objects.values() {
        let Object::Stream(form) = object else {
            continue;
        };
        if form.dict.get(b"Subtype").and_then(Object::as_name).ok() != Some(b"Form") {
            continue;
        }
        let names = own_resources(doc, &form.dict).and_then(|r| resource_dict(doc, &r, b"XObject"));
        for (_, object) in names.iter().flatten() {
            if let Ok(id) = object.as_reference() {
                if dpi.contains_key(&id) {
                    shared.insert(id);
                }
            }
        }
    }
    let uses = rebuilt_dpi(doc, &shared, max_stream_bytes.unwrap_or(MAX_RAW));
    for id in shared {
        match uses.get(&id) {
            Some(&found) => {
                dpi.entry(id).and_modify(|d| *d = d.min(found));
            }
            None => {
                dpi.remove(&id);
            }
        }
    }
}
fn rebuilt_dpi(doc: &Document, images: &HashSet<ObjectId>, cap: u64) -> HashMap<ObjectId, f32> {
    let mut out = HashMap::new();
    if images.is_empty() {
        return out;
    }
    for page in doc.get_pages().into_values() {
        if let Ok(resources) = page_resources(doc, page) {
            let mut state = DpiState {
                doc,
                images,
                cap,
                out: &mut out,
                active: HashSet::new(),
                visits: 0,
            };
            if state
                .contents(
                    &doc.get_page_contents(page),
                    &resources,
                    [1., 0., 0., 1., 0., 0.],
                )
                .is_err()
            {
                return HashMap::new();
            }
        }
    }
    out
}
struct DpiState<'a> {
    doc: &'a Document,
    images: &'a HashSet<ObjectId>,
    cap: u64,
    out: &'a mut HashMap<ObjectId, f32>,
    active: HashSet<ObjectId>,
    visits: usize,
}
impl DpiState<'_> {
    fn contents(
        &mut self,
        contents: &[ObjectId],
        resources: &Dictionary,
        mut matrix: Matrix,
    ) -> Result<()> {
        if self.active.len() > 32 || self.visits > 10_000 {
            return Err(());
        }
        let mut stack = Vec::new();
        for id in contents {
            self.visits += 1;
            if !self.active.insert(*id) {
                return Err(());
            }
            let stream = self
                .doc
                .get_object(*id)
                .and_then(Object::as_stream)
                .map_err(|_| ())?;
            let raw = content_bytes(stream, self.cap)?;
            let mut lex = Lexer { raw: &raw, pos: 0 };
            while let Some(op) = lex.operation()? {
                match op.code {
                    b"q" => {
                        if stack.len() >= 64 {
                            return Err(());
                        }
                        stack.push(matrix);
                    }
                    b"Q" => matrix = stack.pop().ok_or(())?,
                    b"cm" => {
                        op.count(6)?;
                        let mut m = [0.; 6];
                        for (i, t) in m.iter_mut().enumerate() {
                            *t = number(op.args[i])?;
                        }
                        matrix = multiply(m, matrix);
                    }
                    b"Do" => {
                        op.count(1)?;
                        let names = resolve(self.doc, resources.get(b"XObject").map_err(|_| ())?)?
                            .as_dict()
                            .map_err(|_| ())?;
                        let id = names
                            .get(&name(op.args[0])?)
                            .and_then(Object::as_reference)
                            .map_err(|_| ())?;
                        let s = self
                            .doc
                            .get_object(id)
                            .and_then(Object::as_stream)
                            .map_err(|_| ())?;
                        if self.images.contains(&id) {
                            let w = s
                                .dict
                                .get(b"Width")
                                .and_then(Object::as_i64)
                                .map_err(|_| ())? as f64;
                            let h = s
                                .dict
                                .get(b"Height")
                                .and_then(Object::as_i64)
                                .map_err(|_| ())? as f64;
                            let dpi = (w * 72. / matrix[0].hypot(matrix[1]))
                                .max(h * 72. / matrix[2].hypot(matrix[3]))
                                as f32;
                            if dpi.is_finite() && dpi > 0. {
                                self.out
                                    .entry(id)
                                    .and_modify(|d| *d = d.min(dpi))
                                    .or_insert(dpi);
                            }
                        } else if s.dict.get(b"Subtype").and_then(Object::as_name).ok()
                            == Some(b"Form")
                        {
                            let mut local = [1., 0., 0., 1., 0., 0.];
                            if let Ok(m) = s.dict.get(b"Matrix") {
                                let m = m.as_array().map_err(|_| ())?;
                                if m.len() != 6 {
                                    return Err(());
                                }
                                for i in 0..6 {
                                    local[i] = m[i].as_float().map_err(|_| ())? as f64;
                                }
                            }
                            let r = if s.dict.has(b"Resources") {
                                own_resources(self.doc, &s.dict)?
                            } else {
                                resources.clone()
                            };
                            self.contents(&[id], &r, multiply(local, matrix))?;
                        }
                    }
                    b"BI" => {
                        inline_image(
                            &mut lex,
                            Limits {
                                image: MAX_PIXELS * 3,
                                stream: self.cap,
                            },
                        )?;
                    }
                    _ => {}
                }
            }
            self.active.remove(id);
        }
        Ok(())
    }
}
