//! Reconstruye lo que acompaña al dibujo de una página censurada: recursos, Form,
//! nombres y etiquetas. Sólo pasa lo que un visor necesita para pintar igual; una
//! clave, un nombre o un comentario ajenos podrían guardar una copia del texto.
//!
//! No se abre el interior de programas de fuente, CMaps de codificación, perfiles
//! ICC ni datos de imagen, y se conservan los nombres de fuente (`/BaseFont`) y de glifo.
use lopdf::{
    content::{Content, Operation},
    dictionary, Dictionary, Document, Object, ObjectId, Stream,
};
use std::collections::{BTreeMap, BTreeSet};

use super::{graphics, inline, plain_properties};
use crate::options::BudgetMeter;
use crate::replacement::parse_tounicode;
use crate::stream_read::read_bounded;
use crate::EditOptions;

const MAX_DEPTH: usize = 16;
/// Una ligadura larga cabe; una palabra asignada a un solo glifo, no.
const MAX_CHARS_PER_CODE: usize = 4;

/// Tipos de estructura estándar, más `Artifact` y `OC`.
const TAGS: &str = "Document DocumentFragment Part Art Sect Div Aside BlockQuote Caption TOC \
    TOCI Index NonStruct Private Title FENote Sub P H H1 H2 H3 H4 H5 H6 L LI Lbl LBody Table \
    TR TH TD THead TBody TFoot Span Quote Note Reference BibEntry Code Link Annot Ruby RB RT \
    RP Warichu WT WP Figure Formula Form Artifact OC";

/// Quita los puntos marcados y deja en `/Span` las etiquetas no estándar. La
/// estructura se enlaza por MCID, no por la etiqueta, así que sigue siendo válida.
pub(super) fn neutral_marks(content: &mut Content) {
    content
        .operations
        .retain(|op| op.operator != "MP" || inline::is_mark(op));
    for op in &mut content.operations {
        if !matches!(op.operator.as_str(), "BMC" | "BDC") {
            continue;
        }
        if let Some(Object::Name(tag)) = op.operands.first_mut() {
            if !TAGS
                .split_ascii_whitespace()
                .any(|known| known.as_bytes() == tag)
            {
                *tag = b"Span".to_vec();
            }
        }
    }
}

/// Reemplazo de un objeto indirecto. `Header` evita copiar los datos del stream.
enum Change {
    Value(Object),
    Header(Dictionary),
}

/// Objetos ya revisados y sus reemplazos.
#[derive(Default)]
pub(super) struct Rebuilt {
    seen: BTreeSet<ObjectId>,
    changed: BTreeMap<ObjectId, Change>,
}

impl Rebuilt {
    pub(super) fn merge(&mut self, other: Self) {
        self.seen.extend(other.seen);
        self.changed.extend(other.changed);
    }

    pub(super) fn apply(self, doc: &mut Document) {
        for (id, change) in self.changed {
            match (change, doc.objects.get_mut(&id)) {
                (Change::Value(value), Some(object)) => *object = value,
                (Change::Header(dict), Some(Object::Stream(stream))) => stream.dict = dict,
                _ => {}
            }
        }
    }
}

pub(super) struct Rebuilder<'a> {
    pub(super) doc: &'a Document,
    pub(super) opts: &'a EditOptions,
    pub(super) meter: &'a mut BudgetMeter,
    /// Lo aceptado en páginas anteriores.
    pub(super) done: &'a Rebuilt,
    /// Lo de esta página; se descarta si al final se rechaza.
    pub(super) fresh: Rebuilt,
    /// Objetos a medio revisar: volver a uno es un ciclo.
    pub(super) open: Vec<ObjectId>,
}

type Clean = Option<Object>;

impl<'a> Rebuilder<'a> {
    /// Diccionario nuevo de la página. Reescribe en `content` los nombres.
    pub(super) fn page(
        &mut self,
        page: &'a Dictionary,
        resources: Option<&'a Dictionary>,
        content: &mut Content,
    ) -> Option<Dictionary> {
        let mut out = self.numeric(
            page,
            &[
                b"MediaBox",
                b"CropBox",
                b"BleedBox",
                b"TrimBox",
                b"ArtBox",
                b"Rotate",
                b"UserUnit",
                b"StructParents",
                b"Dur",
            ],
        )?;
        out.set("Type", "Page");
        // De las anotaciones responde la inspección.
        out.extend(&keep(page, &[b"Parent", b"Annots"]));
        if let Ok(Object::Name(order)) = page.get(b"Tabs") {
            if matches!(&order[..], b"R" | b"C" | b"S" | b"A" | b"W") {
                out.set("Tabs", Object::Name(order.clone()));
            }
        }
        out.set("Resources", self.resources(resources, content, 0)?);
        if let Ok(group) = page.get(b"Group") {
            out.set("Group", self.group(group, 0)?);
        }
        Some(out)
    }

    fn get(&self, value: &'a Object) -> Option<&'a Object> {
        self.doc.dereference(value).ok().map(|(_, value)| value)
    }

    fn dict(&self, value: &'a Object) -> Option<&'a Dictionary> {
        self.get(value)?.as_dict().ok()
    }

    /// Aplica `clean` al objeto y, si es indirecto, conserva la referencia.
    fn indirect(
        &mut self,
        value: &'a Object,
        depth: usize,
        clean: fn(&mut Self, &'a Object, usize) -> Clean,
    ) -> Clean {
        if depth > MAX_DEPTH {
            return None;
        }
        self.meter.touch_object().ok()?;
        let (id, target) = self.doc.dereference(value).ok()?;
        let Some(id) = id else {
            return clean(self, target, depth + 1);
        };
        if !self.done.seen.contains(&id) && !self.fresh.seen.contains(&id) {
            if self.open.contains(&id) {
                return None;
            }
            self.open.push(id);
            let cleaned = clean(self, target, depth + 1)?;
            self.open.pop();
            if cleaned != *target {
                self.fresh.changed.insert(id, Change::Value(cleaned));
            }
            self.fresh.seen.insert(id);
        }
        Some(Object::Reference(id))
    }

    /// Como `indirect` para un stream del que sólo cambia el diccionario.
    fn stream(
        &mut self,
        value: &'a Object,
        depth: usize,
        header: fn(&mut Self, &'a Stream, usize) -> Option<Dictionary>,
    ) -> Clean {
        if depth > MAX_DEPTH {
            return None;
        }
        self.meter.touch_object().ok()?;
        let (id, target) = self.doc.dereference(value).ok()?;
        let (id, stream) = (id?, target.as_stream().ok()?);
        if !self.done.seen.contains(&id) && !self.fresh.seen.contains(&id) {
            if self.open.contains(&id) {
                return None;
            }
            self.open.push(id);
            let mut dict = header(self, stream, depth + 1)?;
            self.open.pop();
            dict.extend(&self.encoding(&stream.dict)?);
            if dict != stream.dict {
                self.fresh.changed.insert(id, Change::Header(dict));
            }
            self.fresh.seen.insert(id);
        }
        Some(Object::Reference(id))
    }

    /// `/Length`, `/Filter` y `/DecodeParms`.
    fn encoding(&mut self, dict: &'a Dictionary) -> Option<Dictionary> {
        let mut out = keep(dict, &[b"Length"]);
        let list = |value: &'a Object| match value {
            Object::Array(items) => items.iter().collect(),
            other => vec![other],
        };
        if let Ok(filter) = dict.get(b"Filter") {
            let mut names = Vec::new();
            for filter in list(self.get(filter)?) {
                let name = self.get(filter)?.as_name().ok()?;
                if !matches!(
                    name,
                    b"FlateDecode"
                        | b"LZWDecode"
                        | b"ASCIIHexDecode"
                        | b"ASCII85Decode"
                        | b"RunLengthDecode"
                        | b"CCITTFaxDecode"
                        | b"JBIG2Decode"
                        | b"DCTDecode"
                        | b"JPXDecode"
                ) {
                    return None;
                }
                names.push(Object::Name(name.to_vec()));
            }
            out.set("Filter", names);
        }
        if let Ok(parms) = dict.get(b"DecodeParms") {
            let mut all = Vec::new();
            for parms in list(self.get(parms)?) {
                all.push(match self.get(parms)? {
                    Object::Dictionary(parms) => {
                        let mut clean = self.numeric(parms, PARMS)?;
                        if let Ok(globals) = parms.get(b"JBIG2Globals") {
                            clean.set("JBIG2Globals", self.stream(globals, 0, Self::opaque)?);
                        }
                        clean.into()
                    }
                    _ => Object::Null,
                });
            }
            out.set("DecodeParms", all);
        }
        Some(out)
    }

    /// Stream cuyo interior no se revisa: sólo números en el diccionario.
    fn opaque(&mut self, stream: &'a Stream, _: usize) -> Option<Dictionary> {
        let mut out = self.numeric(
            &stream.dict,
            &[b"Length1", b"Length2", b"Length3", b"N", b"Range", b"WMode"],
        )?;
        // Formato del programa de fuente.
        if let Ok(Object::Name(kind)) = stream.dict.get(b"Subtype") {
            if matches!(
                &kind[..],
                b"Type1C" | b"CIDFontType0C" | b"OpenType" | b"TrueType"
            ) {
                out.set("Subtype", Object::Name(kind.clone()));
            }
        }
        // Sin Alternate el visor usa el espacio Device que corresponde a N.
        Some(out)
    }

    /// Copia las claves pedidas; `None` si alguna no son números, booleanos o null.
    fn numeric(&self, dict: &'a Dictionary, keys: &[&[u8]]) -> Option<Dictionary> {
        let mut out = Dictionary::new();
        for &key in keys {
            if let Ok(value) = dict.get(key) {
                out.set(key, self.numbers(value, 0)?);
            }
        }
        Some(out)
    }

    fn numbers(&self, value: &'a Object, depth: usize) -> Clean {
        if depth > 4 {
            return None;
        }
        match self.get(value)? {
            Object::Array(items) => items
                .iter()
                .map(|item| self.numbers(item, depth + 1))
                .collect::<Option<Vec<_>>>()
                .map(Object::Array),
            v @ (Object::Integer(_) | Object::Real(_) | Object::Boolean(_) | Object::Null) => {
                Some(v.clone())
            }
            _ => None,
        }
    }

    /// Recursos con sólo lo que `content` usa, bajo nombres nuevos.
    fn resources(
        &mut self,
        source: Option<&'a Dictionary>,
        content: &mut Content,
        depth: usize,
    ) -> Option<Dictionary> {
        let mut out: BTreeMap<&str, Dictionary> = BTreeMap::new();
        let mut names: BTreeMap<(&str, Vec<u8>), String> = BTreeMap::new();
        let category = |this: &Self, kind: &str| {
            source
                .and_then(|r| r.get(kind.as_bytes()).ok())
                .and_then(|c| this.dict(c))
        };
        for op in &mut content.operations {
            let Operation { operator, operands } = op;
            if operator == "BDC" {
                // Las propiedades por nombre pasan a la propia operación.
                if let Some(Object::Name(name)) = operands.get(1) {
                    let named = category(self, "Properties")?.get(name).ok()?;
                    operands[1] = plain_properties(self.dict(named)?).into();
                }
                continue;
            }
            let (kind, prefix) = match operator.as_str() {
                "Tf" => ("Font", 'F'),
                "gs" => ("ExtGState", 'G'),
                "Do" => ("XObject", 'X'),
                "CS" | "cs" => ("ColorSpace", 'C'),
                "SCN" | "scn" if matches!(operands.last(), Some(Object::Name(_))) => {
                    ("Pattern", 'P')
                }
                _ => continue,
            };
            let operand = match kind {
                "Pattern" => operands.last_mut(),
                _ => operands.first_mut(),
            };
            let Some(Object::Name(name)) = operand else {
                return None;
            };
            if kind == "ColorSpace" && (device(name) || name == b"Pattern") {
                continue;
            }
            let next = names.len();
            if let Some(new) = names.get(&(kind, name.clone())) {
                *name = new.clone().into_bytes();
                continue;
            }
            let entries = category(self, kind)?;
            let mut entry = entries.get(name).ok()?;
            if kind == "ColorSpace" {
                // Un espacio puede ser alias de otro.
                for _ in 0..MAX_DEPTH {
                    match self.get(entry)? {
                        Object::Name(alias) if !device(alias) && alias != b"Pattern" => {
                            entry = entries.get(alias).ok()?
                        }
                        _ => break,
                    }
                }
            }
            let clean = match kind {
                "Font" => self.indirect(entry, depth, Self::font)?,
                "XObject" => self.xobject(entry, depth)?,
                "ColorSpace" => self.indirect(entry, depth, Self::color)?,
                "Pattern" => self.indirect(entry, depth, Self::pattern)?,
                _ => self.indirect(entry, depth, Self::extgstate)?,
            };
            let new = format!("{prefix}{next}");
            out.entry(kind).or_default().set(new.as_bytes(), clean);
            names.insert((kind, name.clone()), new.clone());
            *name = new.into_bytes();
        }
        for key in ["DefaultGray", "DefaultRGB", "DefaultCMYK"] {
            if let Some(value) =
                category(self, "ColorSpace").and_then(|c| c.get(key.as_bytes()).ok())
            {
                let clean = self.indirect(value, depth, Self::color)?;
                out.entry("ColorSpace").or_default().set(key, clean);
            }
        }
        Some(out.into_iter().map(|(k, v)| (k, v.into())).collect())
    }

    fn xobject(&mut self, value: &'a Object, depth: usize) -> Clean {
        let stream = self.get(value)?.as_stream().ok()?;
        match stream.dict.get(b"Subtype").and_then(Object::as_name) {
            Ok(b"Image") => self.stream(value, depth, Self::image),
            Ok(b"Form") => self.indirect(value, depth, Self::form),
            _ => None,
        }
    }

    fn form(&mut self, value: &'a Object, depth: usize) -> Clean {
        let mut out = dictionary! { "Type" => "XObject", "Subtype" => "Form" };
        let source = &value.as_stream().ok()?.dict;
        out.extend(&self.numeric(source, &[b"FormType", b"StructParent", b"StructParents"])?);
        if let Ok(group) = source.get(b"Group") {
            out.set("Group", self.group(group, depth)?);
        }
        self.drawing(value, out, depth)
    }

    fn pattern(&mut self, value: &'a Object, depth: usize) -> Clean {
        let source = match value {
            Object::Stream(stream) => &stream.dict,
            other => other.as_dict().ok()?,
        };
        let mut out = self.numeric(
            source,
            &[
                b"PatternType",
                b"PaintType",
                b"TilingType",
                b"XStep",
                b"YStep",
            ],
        )?;
        out.set("Type", "Pattern");
        if let Object::Stream(_) = value {
            return self.drawing(value, out, depth);
        }
        out.extend(&self.numeric(source, &[b"Matrix"])?);
        let shading = source.get(b"Shading").ok()?;
        out.set("Shading", self.indirect(shading, depth, Self::shading)?);
        if let Ok(state) = source.get(b"ExtGState") {
            out.set("ExtGState", self.indirect(state, depth, Self::extgstate)?);
        }
        Some(out.into())
    }

    /// Contenido de un Form o de un mosaico: sólo gráficos, sin texto.
    fn drawing(&mut self, value: &'a Object, mut out: Dictionary, depth: usize) -> Clean {
        let stream = value.as_stream().ok()?;
        let cap = self
            .opts
            .max_decompressed_bytes
            .min(self.meter.remaining_bytes());
        let raw = read_bounded(self.doc, stream, cap, self.meter).ok()?;
        self.meter.charge_bytes(raw.len()).ok()?;
        let mut content = Content::decode(&raw).ok()?;
        neutral_marks(&mut content);
        content.operations.iter().all(only_graphics).then_some(())?;
        out.extend(&self.numeric(&stream.dict, &[b"BBox", b"Matrix"])?);
        let source = match stream.dict.get(b"Resources") {
            Ok(resources) => Some(self.dict(resources)?),
            Err(_) => None,
        };
        out.set("Resources", self.resources(source, &mut content, depth)?);
        let mut stream = Stream::new(out, content.encode().ok()?);
        stream.compress().ok()?;
        Some(stream.into())
    }

    fn shading(&mut self, value: &'a Object, depth: usize) -> Clean {
        let source = match value {
            Object::Stream(stream) => &stream.dict,
            other => other.as_dict().ok()?,
        };
        let mut out = self.numeric(
            source,
            &[
                b"ShadingType",
                b"Background",
                b"BBox",
                b"AntiAlias",
                b"Coords",
                b"Domain",
                b"Extend",
                b"Matrix",
                b"BitsPerCoordinate",
                b"BitsPerComponent",
                b"BitsPerFlag",
                b"Decode",
                b"VerticesPerRow",
            ],
        )?;
        let color = source.get(b"ColorSpace").ok()?;
        out.set("ColorSpace", self.indirect(color, depth, Self::color)?);
        if let Ok(function) = source.get(b"Function") {
            let clean = match self.get(function)? {
                Object::Array(all) => self.functions(all, depth)?,
                _ => self.indirect(function, depth, Self::function)?,
            };
            out.set("Function", clean);
        }
        let Object::Stream(stream) = value else {
            return Some(out.into());
        };
        out.extend(&self.encoding(&stream.dict)?);
        Some(Object::Stream(Stream::new(out, stream.content.clone())))
    }

    fn functions(&mut self, all: &'a [Object], depth: usize) -> Clean {
        all.iter()
            .map(|f| self.indirect(f, depth, Self::function))
            .collect::<Option<Vec<_>>>()
            .map(Object::Array)
    }

    fn extgstate(&mut self, value: &'a Object, _: usize) -> Clean {
        let mut out = dictionary! { "Type" => "ExtGState" };
        for (key, value) in value.as_dict().ok()? {
            let value = self.get(value)?;
            let clean = match (&key[..], value) {
                (b"Type", _) => continue,
                (b"BM", Object::Name(name)) => BLEND_MODES
                    .split_ascii_whitespace()
                    .any(|known| known.as_bytes() == name)
                    .then(|| value.clone())?,
                (b"RI", _) => graphics::intent(value).map(|()| value.clone())?,
                (b"SMask", Object::Name(name)) if name == b"None" => value.clone(),
                (b"TR" | b"TR2" | b"BG2" | b"UCR2" | b"HT", Object::Name(name))
                    if matches!(&name[..], b"Default" | b"Identity") =>
                {
                    value.clone()
                }
                (
                    b"LW" | b"LC" | b"LJ" | b"ML" | b"D" | b"OP" | b"op" | b"OPM" | b"FL" | b"SM"
                    | b"SA" | b"CA" | b"ca" | b"AIS" | b"TK",
                    _,
                ) => self.numbers(value, 0)?,
                _ => return None,
            };
            out.set(key.clone(), clean);
        }
        Some(out.into())
    }

    fn group(&mut self, value: &'a Object, depth: usize) -> Clean {
        let group = self.dict(value)?;
        if self.get(group.get(b"S").ok()?)?.as_name().ok()? != b"Transparency" {
            return None;
        }
        let mut out = self.numeric(group, &[b"I", b"K"])?;
        out.set("S", "Transparency");
        if let Ok(color) = group.get(b"CS") {
            out.set("CS", self.indirect(color, depth, Self::color)?);
        }
        Some(out.into())
    }

    fn image(&mut self, stream: &'a Stream, depth: usize) -> Option<Dictionary> {
        let source = &stream.dict;
        // Quitar una capa opcional mostraría lo que estaba oculto.
        if source.has(b"OC") {
            return None;
        }
        let mut out = self.numeric(
            source,
            &[
                b"Width",
                b"Height",
                b"BitsPerComponent",
                b"ImageMask",
                b"Decode",
                b"Interpolate",
                b"SMaskInData",
                b"StructParent",
                b"Matte",
                b"ColorTransform",
            ],
        )?;
        out.set("Type", "XObject");
        out.set("Subtype", "Image");
        if let Ok(value) = source.get(b"Intent") {
            graphics::intent(value)?;
            out.set("Intent", value.clone());
        }
        if let Ok(color) = source.get(b"ColorSpace") {
            out.set("ColorSpace", self.indirect(color, depth, Self::color)?);
        }
        for key in ["SMask", "Mask"] {
            if let Ok(mask) = source.get(key.as_bytes()) {
                match self.get(mask)? {
                    Object::Stream(_) => out.set(key, self.stream(mask, depth, Self::image)?),
                    // Un rango de colores.
                    _ => out.set(key, self.numbers(mask, 0)?),
                }
            }
        }
        Some(out)
    }

    fn color(&mut self, value: &'a Object, depth: usize) -> Clean {
        let items = match value {
            Object::Name(name) => return device(name).then(|| value.clone()),
            other => other.as_array().ok()?,
        };
        let kind = self.get(items.first()?)?.as_name().ok()?;
        let name = Object::Name(kind.to_vec());
        Some(Object::Array(match (kind, &items[1..]) {
            (b"ICCBased", [profile]) => vec![name, self.stream(profile, depth, Self::opaque)?],
            (b"CalGray" | b"CalRGB" | b"Lab", [dict]) => {
                let keys: [&[u8]; 5] =
                    [b"WhitePoint", b"BlackPoint", b"Gamma", b"Matrix", b"Range"];
                vec![name, self.numeric(self.dict(dict)?, &keys)?.into()]
            }
            (b"Indexed", [base, high, table]) => {
                let high = self.get(high)?.as_i64().ok()?;
                let size = self.components(base)? * (usize::try_from(high).ok()?.min(255) + 1);
                let table = match self.get(table)? {
                    // Lo que sobra de la paleta no lo usa nadie.
                    Object::String(bytes, format) => {
                        Object::String(bytes[..bytes.len().min(size)].to_vec(), *format)
                    }
                    _ => self.stream(table, depth, Self::opaque)?,
                };
                let base = self.indirect(base, depth, Self::color)?;
                vec![name, base, high.into(), table]
            }
            (b"Separation", [colorant, alternate, tint]) => vec![
                name,
                self.colorant(colorant)?,
                self.indirect(alternate, depth, Self::color)?,
                self.indirect(tint, depth, Self::function)?,
            ],
            // Los atributos, opcionales, sólo describen las tintas.
            (b"DeviceN", [colorants, alternate, tint, ..]) => {
                let colorants = self.get(colorants)?.as_array().ok()?;
                let colorants: Option<Vec<_>> =
                    colorants.iter().map(|c| self.colorant(c)).collect();
                vec![
                    name,
                    colorants?.into(),
                    self.indirect(alternate, depth, Self::color)?,
                    self.indirect(tint, depth, Self::function)?,
                ]
            }
            (b"Pattern", []) => vec![name],
            (b"Pattern", [base]) => vec![name, self.indirect(base, depth, Self::color)?],
            _ => return None,
        }))
    }

    /// El nombre de una tinta plana es libre: sólo pasan las de proceso.
    fn colorant(&self, value: &'a Object) -> Clean {
        let value = self.get(value)?;
        matches!(
            value.as_name().ok()?,
            b"Cyan" | b"Magenta" | b"Yellow" | b"Black" | b"All" | b"None"
        )
        .then(|| value.clone())
    }

    fn components(&self, value: &'a Object) -> Option<usize> {
        let items = match self.get(value)? {
            Object::Name(name) => return device_components(name),
            other => other.as_array().ok()?,
        };
        match self.get(items.first()?)?.as_name().ok()? {
            b"ICCBased" => {
                let profile = self.get(items.get(1)?)?.as_stream().ok()?;
                let n = self.get(profile.dict.get(b"N").ok()?)?.as_i64().ok()?;
                usize::try_from(n).ok().filter(|n| *n <= 4)
            }
            b"CalGray" | b"Separation" => Some(1),
            b"CalRGB" | b"Lab" => Some(3),
            b"DeviceN" => Some(self.get(items.get(1)?)?.as_array().ok()?.len()),
            _ => None,
        }
    }

    fn function(&mut self, value: &'a Object, depth: usize) -> Clean {
        let dict = match value {
            Object::Stream(stream) => &stream.dict,
            other => other.as_dict().ok()?,
        };
        let mut out = self.numeric(
            dict,
            &[
                b"FunctionType",
                b"Domain",
                b"Range",
                b"C0",
                b"C1",
                b"N",
                b"Bounds",
                b"Encode",
                b"Decode",
                b"Size",
                b"BitsPerSample",
                b"Order",
            ],
        )?;
        if let Ok(functions) = dict.get(b"Functions") {
            let functions = self.get(functions)?.as_array().ok()?;
            out.set("Functions", self.functions(functions, depth)?);
        }
        let Object::Stream(stream) = value else {
            return Some(out.into());
        };
        if out.get(b"FunctionType").and_then(Object::as_i64).ok()? == 4 {
            let cap = MAX_CALCULATOR_BYTES.min(self.meter.remaining_bytes());
            let program = read_bounded(self.doc, stream, cap, self.meter).ok()?;
            calculator(&program)?;
        }
        out.extend(&self.encoding(&stream.dict)?);
        Some(Object::Stream(Stream::new(out, stream.content.clone())))
    }

    fn font(&mut self, value: &'a Object, depth: usize) -> Clean {
        let source = value.as_dict().ok()?;
        let mut out = self.numeric(
            source,
            &[
                b"FirstChar",
                b"LastChar",
                b"Widths",
                b"W",
                b"DW",
                b"W2",
                b"DW2",
            ],
        )?;
        out.set("Type", "Font");
        let kind = self.get(source.get(b"Subtype").ok()?)?.as_name().ok()?;
        if !matches!(
            kind,
            b"Type0" | b"Type1" | b"MMType1" | b"TrueType" | b"CIDFontType0" | b"CIDFontType2"
        ) {
            return None;
        }
        out.set("Subtype", Object::Name(kind.to_vec()));
        let base = self.get(source.get(b"BaseFont").ok()?)?;
        base.as_name().ok()?;
        out.set("BaseFont", base.clone());
        if let Ok(encoding) = source.get(b"Encoding") {
            out.set(
                "Encoding",
                match self.get(encoding)? {
                    name @ Object::Name(n) if encoding_name(n) => name.clone(),
                    Object::Dictionary(_) => self.indirect(encoding, depth, Self::differences)?,
                    Object::Stream(_) => self.stream(encoding, depth, Self::cmap)?,
                    _ => return None,
                },
            );
        }
        if let Ok(map) = source.get(b"ToUnicode") {
            out.set(
                "ToUnicode",
                match self.get(map)? {
                    name @ Object::Name(n) if encoding_name(n) => name.clone(),
                    _ => self.indirect(map, depth, Self::tounicode)?,
                },
            );
        }
        if let Ok(descriptor) = source.get(b"FontDescriptor") {
            out.set(
                "FontDescriptor",
                self.indirect(descriptor, depth, Self::descriptor)?,
            );
        }
        if let Ok(fonts) = source.get(b"DescendantFonts") {
            let fonts = self.get(fonts)?.as_array().ok()?;
            let fonts: Option<Vec<_>> = fonts
                .iter()
                .map(|font| self.indirect(font, depth, Self::font))
                .collect();
            out.set("DescendantFonts", fonts?);
        }
        if let Ok(info) = source.get(b"CIDSystemInfo") {
            out.set("CIDSystemInfo", self.system_info(info)?);
        }
        if let Ok(map) = source.get(b"CIDToGIDMap") {
            out.set(
                "CIDToGIDMap",
                match self.get(map)? {
                    name @ Object::Name(n) if n == b"Identity" => name.clone(),
                    _ => self.stream(map, depth, Self::opaque)?,
                },
            );
        }
        Some(out.into())
    }

    fn system_info(&self, value: &'a Object) -> Clean {
        let source = self.dict(value)?;
        let mut out = self.numeric(source, &[b"Supplement"])?;
        for (key, known) in [
            ("Registry", &[b"Adobe".as_slice()][..]),
            (
                "Ordering",
                &[
                    b"Identity".as_slice(),
                    b"UCS",
                    b"Japan1",
                    b"GB1",
                    b"CNS1",
                    b"Korea1",
                    b"KR",
                ][..],
            ),
        ] {
            let text = self.get(source.get(key.as_bytes()).ok()?)?;
            if !known.contains(&text.as_str().ok()?) {
                return None;
            }
            out.set(key, text.clone());
        }
        Some(out.into())
    }

    fn cmap(&mut self, stream: &'a Stream, depth: usize) -> Option<Dictionary> {
        let mut out = self.opaque(stream, depth)?;
        out.set("Type", "CMap");
        out.set("CMapName", "Custom");
        out.set(
            "CIDSystemInfo",
            self.system_info(stream.dict.get(b"CIDSystemInfo").ok()?)?,
        );
        if let Ok(parent) = stream.dict.get(b"UseCMap") {
            let parent = self.get(parent)?;
            if !encoding_name(parent.as_name().ok()?) {
                return None;
            }
            out.set("UseCMap", parent.clone());
        }
        Some(out)
    }

    /// El CMap se escribe de nuevo desde su tabla: sus comentarios, nombres y
    /// textos no se usan, y la tabla no puede asignar una palabra a un glifo.
    fn tounicode(&mut self, value: &'a Object, _: usize) -> Clean {
        let cap = self
            .opts
            .max_decompressed_bytes
            .min(self.meter.remaining_bytes());
        let map = read_bounded(self.doc, value.as_stream().ok()?, cap, self.meter).ok()?;
        self.meter.charge_bytes(map.len()).ok()?;
        let map: BTreeMap<_, _> = parse_tounicode(&map).into_iter().collect();
        let hex = |bytes: &[u8]| -> String { bytes.iter().map(|b| format!("{b:02X}")).collect() };
        let mut out = String::from(
            "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
             /CMapName /Custom def\n/CMapType 2 def\n",
        );
        let lengths: BTreeSet<_> = map.keys().map(Vec::len).collect();
        for length in lengths {
            out += &format!(
                "1 begincodespacerange\n<{}> <{}>\nendcodespacerange\n",
                hex(&vec![0; length]),
                hex(&vec![255; length])
            );
        }
        let entries: Vec<_> = map.iter().collect();
        for chunk in entries.chunks(100) {
            out += &format!("{} beginbfchar\n", chunk.len());
            for (code, text) in chunk {
                if text.chars().count() > MAX_CHARS_PER_CODE {
                    return None;
                }
                let text: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
                out += &format!("<{}> <{}>\n", hex(code), hex(&text));
            }
            out += "endbfchar\n";
        }
        out += "endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n";
        let mut stream = Stream::new(Dictionary::new(), out.into_bytes());
        stream.compress().ok()?;
        Some(stream.into())
    }

    fn differences(&mut self, value: &'a Object, _: usize) -> Clean {
        let source = value.as_dict().ok()?;
        let mut out = dictionary! { "Type" => "Encoding" };
        if let Ok(base) = source.get(b"BaseEncoding") {
            let base = self.get(base)?;
            if !encoding_name(base.as_name().ok()?) {
                return None;
            }
            out.set("BaseEncoding", base.clone());
        }
        if let Ok(list) = source.get(b"Differences") {
            let list = self.get(list)?;
            list.as_array().ok()?.iter().try_for_each(|item| {
                matches!(item, Object::Integer(_) | Object::Name(_)).then_some(())
            })?;
            out.set("Differences", list.clone());
        }
        Some(out.into())
    }

    fn descriptor(&mut self, value: &'a Object, depth: usize) -> Clean {
        let source = value.as_dict().ok()?;
        let mut out = self.numeric(
            source,
            &[
                b"Flags",
                b"FontBBox",
                b"ItalicAngle",
                b"Ascent",
                b"Descent",
                b"Leading",
                b"CapHeight",
                b"XHeight",
                b"StemV",
                b"StemH",
                b"AvgWidth",
                b"MaxWidth",
                b"MissingWidth",
                b"FontWeight",
            ],
        )?;
        out.set("Type", "FontDescriptor");
        if let Ok(name) = source.get(b"FontName") {
            let name = self.get(name)?;
            name.as_name().ok()?;
            out.set("FontName", name.clone());
        }
        for key in ["FontFile", "FontFile2", "FontFile3"] {
            if let Ok(program) = source.get(key.as_bytes()) {
                out.set(key, self.stream(program, depth, Self::opaque)?);
            }
        }
        Some(out.into())
    }
}

pub(super) const PARMS: &[&[u8]] = &[
    b"Predictor",
    b"Colors",
    b"BitsPerComponent",
    b"Columns",
    b"EarlyChange",
    b"K",
    b"EndOfLine",
    b"EncodedByteAlign",
    b"Rows",
    b"EndOfBlock",
    b"BlackIs1",
    b"DamagedRowsBeforeError",
    b"ColorTransform",
];

pub(super) fn device_components(name: &[u8]) -> Option<usize> {
    match name {
        b"DeviceGray" | b"G" => Some(1),
        b"DeviceRGB" | b"RGB" => Some(3),
        b"DeviceCMYK" | b"CMYK" => Some(4),
        _ => None,
    }
}

const BLEND_MODES: &str = "Normal Compatible Multiply Screen Overlay Darken Lighten ColorDodge \
    ColorBurn HardLight SoftLight Difference Exclusion Hue Saturation Color Luminosity";

/// Operador conocido que no muestra texto, con operandos que sólo son números o un
/// nombre que `resources` cambia.
fn only_graphics(op: &Operation) -> bool {
    fn number(value: &Object) -> bool {
        match value {
            Object::Array(items) => items.iter().all(|i| graphics::number(i).is_some()),
            other => graphics::number(other).is_some(),
        }
    }
    let operands = &op.operands[..];
    match op.operator.as_str() {
        "gs" | "Do" => operands.len() == 1,
        "CS" | "cs" => matches!(operands, [Object::Name(_)]),
        "Tf" => matches!(operands, [Object::Name(_), size] if number(size)),
        "SCN" | "scn" => match operands.split_last() {
            Some((Object::Name(_), rest)) => rest.iter().all(number),
            _ => operands.iter().all(number),
        },
        "ri" => matches!(operands, [intent] if graphics::intent(intent).is_some()),
        "BMC" => true, // neutral_marks ya fijó la etiqueta
        other => {
            "q Q cm w J j M d i m l c v y h re S s f F f* B B* b b* n W W* g G rg RG k K SC sc \
             BT ET Tc Tw Tz TL Ts Tr Td TD Tm T* EMC BX EX MP"
                .split_ascii_whitespace()
                .any(|known| known == other)
                && (other == "MP" || operands.iter().all(number))
        }
    }
}

fn device(name: &[u8]) -> bool {
    matches!(name, b"DeviceGray" | b"DeviceRGB" | b"DeviceCMYK")
}

/// Codificaciones y CMap predefinidos por ISO 32000.
fn encoding_name(name: &[u8]) -> bool {
    "WinAnsiEncoding MacRomanEncoding MacExpertEncoding StandardEncoding PDFDocEncoding \
     Identity-H Identity-V H V EUC-H EUC-V Ext-RKSJ-H Ext-RKSJ-V Add-RKSJ-H Add-RKSJ-V \
     GB-EUC-H GB-EUC-V GBpc-EUC-H GBpc-EUC-V GBK-EUC-H GBK-EUC-V GBKp-EUC-H GBKp-EUC-V \
     GBK2K-H GBK2K-V UniGB-UCS2-H UniGB-UCS2-V UniGB-UTF16-H UniGB-UTF16-V \
     B5pc-H B5pc-V HKscs-B5-H HKscs-B5-V ETen-B5-H ETen-B5-V ETenms-B5-H ETenms-B5-V \
     CNS-EUC-H CNS-EUC-V UniCNS-UCS2-H UniCNS-UCS2-V UniCNS-UTF16-H UniCNS-UTF16-V \
     83pv-RKSJ-H 90ms-RKSJ-H 90ms-RKSJ-V 90msp-RKSJ-H 90msp-RKSJ-V 90pv-RKSJ-H \
     UniJIS-UCS2-H UniJIS-UCS2-V UniJIS-UCS2-HW-H UniJIS-UCS2-HW-V UniJIS-UTF16-H \
     UniJIS-UTF16-V KSC-EUC-H KSC-EUC-V KSCms-UHC-H KSCms-UHC-V KSCms-UHC-HW-H \
     KSCms-UHC-HW-V KSCpc-EUC-H UniKS-UCS2-H UniKS-UCS2-V UniKS-UTF16-H UniKS-UTF16-V"
        .split_ascii_whitespace()
        .any(|known| known.as_bytes() == name)
}

const MAX_CALCULATOR_BYTES: usize = 1 << 16;

/// Función PostScript formada sólo por números y operadores conocidos.
fn calculator(program: &[u8]) -> Option<()> {
    let known = "abs add atan ceiling cos cvi cvr div exp floor idiv ln log mod mul neg round \
                 sin sqrt sub truncate and bitshift eq false ge gt le lt ne not or true xor if \
                 ifelse copy dup exch index pop roll";
    let text = std::str::from_utf8(program).ok()?;
    text.split(|c: char| c.is_ascii_whitespace() || matches!(c, '{' | '}' | '\0'))
        .filter(|token| !token.is_empty())
        .all(|token| {
            known.split_ascii_whitespace().any(|op| op == token)
                || (token
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'.' | b'-' | b'+'))
                    && token.parse::<f64>().is_ok())
        })
        .then_some(())
}

fn keep(source: &Dictionary, keys: &[&[u8]]) -> Dictionary {
    let mut out = Dictionary::new();
    for &key in keys {
        if let Ok(value) = source.get(key) {
            out.set(key, value.clone());
        }
    }
    out
}
