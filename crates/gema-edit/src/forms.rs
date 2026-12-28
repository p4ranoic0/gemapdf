//! Vuelca en la página los Form XObject con texto, para que borrar, reemplazar y
//! censurar lo traten como texto de la página.
//!
//! Sólo si pintan igual sueltos: sin grupo de transparencia, capa, estructura
//! propia ni operadores desconocidos. Los demás se dejan como están.

use std::collections::{HashMap, HashSet};

use lopdf::content::{Content, Operation};
use lopdf::{dictionary, Dictionary, Document, Object, ObjectId, Stream};

use crate::options::{BudgetMeter, EditOptions};
use crate::stream_read::{read_bounded, read_page_content_bounded};

const MAX_DEPTH: usize = 8;
const CATEGORIES: [&str; 7] = [
    "Font",
    "XObject",
    "ExtGState",
    "ColorSpace",
    "Pattern",
    "Shading",
    "Properties",
];
const DEVICE_SPACES: [&[u8]; 4] = [b"DeviceGray", b"DeviceRGB", b"DeviceCMYK", b"Pattern"];

struct Form {
    operations: Vec<Operation>,
    resources: Dictionary,
}

/// Lo que hace falta para leer un Form desde una página.
struct Reader<'a> {
    doc: &'a Document,
    opts: &'a EditOptions,
    meter: &'a mut BudgetMeter,
    /// La página tiene estructura: los MCID de un Form chocarían con los suyos.
    tagged: bool,
}

/// Página antes del volcado, para deshacerlo si al final no se cambia nada.
pub(crate) struct Inlined {
    page: Dictionary,
    contents: Vec<ObjectId>,
    /// Form volcados y su nombre original.
    pub forms: HashMap<ObjectId, Vec<u8>>,
}

impl Inlined {
    /// Objetos donde sigue el texto original.
    pub fn sources(&self) -> impl Iterator<Item = ObjectId> + '_ {
        self.forms.keys().chain(&self.contents).copied()
    }

    pub fn undo(self, doc: &mut Document, page_id: ObjectId) {
        doc.objects.insert(page_id, self.page.into());
    }
}

/// `None` si no hay nada que volcar o algo impide hacerlo con seguridad. El stream
/// anterior y los Form quedan en el documento hasta que se poden los huérfanos.
pub(crate) fn inline_text_forms(
    doc: &mut Document,
    page_id: ObjectId,
    opts: &EditOptions,
    meter: &mut BudgetMeter,
) -> Option<Inlined> {
    let mut resources = page_resources(doc, page_id)?;
    if !sub_dict(doc, &resources, b"XObject")?
        .iter()
        .any(|(_, value)| form_stream(doc, value).is_some())
    {
        return None;
    }
    // lopdf se salta las entradas de /Contents que no entiende: no perderlas.
    let is_stream = |value: &Object| {
        value
            .as_reference()
            .is_ok_and(|id| matches!(doc.objects.get(&id), Some(Object::Stream(_))))
    };
    let contents = doc.get_dictionary(page_id).ok()?.get(b"Contents").ok()?;
    let readable = match doc.dereference(contents).ok()?.1 {
        Object::Array(items) => items.iter().all(is_stream),
        _ => is_stream(contents),
    };
    if !readable {
        return None;
    }
    let bytes = read_page_content_bounded(doc, page_id, opts, meter).ok()?;
    let mut operations = Content::decode(&bytes).ok()?.operations;
    if operations.iter().any(|op| op.operator == "BI") {
        return None;
    }
    for name in CATEGORIES {
        if let Some(dict) = sub_dict(doc, &resources, name.as_bytes()).cloned() {
            resources.set(name, dict);
        }
    }
    let mut forms = HashMap::new();
    let mut reader = Reader {
        doc,
        opts,
        meter,
        tagged: doc.get_dictionary(page_id).ok()?.has(b"StructParents"),
    };
    for _ in 0..MAX_DEPTH {
        let Some(next) = reader.expand(&operations, &mut resources, &mut forms)? else {
            break;
        };
        operations = next;
    }
    if forms.is_empty() {
        return None;
    }
    let used: HashSet<&[u8]> = operations
        .iter()
        .filter(|op| op.operator == "Do")
        .filter_map(|op| op.operands.first()?.as_name().ok())
        .collect();
    if let Ok(xobjects) = resources.get_mut(b"XObject").and_then(Object::as_dict_mut) {
        let gone: Vec<Vec<u8>> = xobjects
            .iter()
            .filter(|(name, value)| {
                !used.contains(name.as_slice())
                    && value.as_reference().is_ok_and(|id| forms.contains_key(&id))
            })
            .map(|(name, _)| name.clone())
            .collect();
        for name in gone {
            xobjects.remove(&name);
        }
    }
    let bytes = Content { operations }.encode().ok()?;
    let page = doc.get_dictionary(page_id).ok()?.clone();
    let old_contents = doc.get_page_contents(page_id);
    let mut stream = Stream::new(dictionary! {}, bytes);
    let _ = stream.compress();
    let contents = doc.add_object(stream);
    let dict = doc.get_dictionary_mut(page_id).ok()?;
    dict.set("Contents", contents);
    dict.set("Resources", resources);
    Some(Inlined {
        page,
        contents: old_contents,
        forms,
    })
}

impl Reader<'_> {
    /// Un nivel de volcado. `None`: abandonar; `Some(None)`: ya no queda nada.
    fn expand(
        &mut self,
        operations: &[Operation],
        resources: &mut Dictionary,
        forms: &mut HashMap<ObjectId, Vec<u8>>,
    ) -> Option<Option<Vec<Operation>>> {
        let mut known: HashMap<Vec<u8>, Option<Vec<Operation>>> = HashMap::new();
        let mut output = Vec::new();
        let mut changed = false;
        let mut in_text = false;
        let mut in_path = false;
        for op in operations {
            match op.operator.as_str() {
                "BT" => in_text = true,
                "ET" => in_text = false,
                other => in_path = path_open(other, in_path),
            }
            let name = op.operands.first().and_then(|o| o.as_name().ok());
            if let (false, false, "Do", Some(name)) = (in_text, in_path, op.operator.as_str(), name)
            {
                if !known.contains_key(name) {
                    let id = entry(self.doc, resources, "XObject", name)
                        .and_then(|value| value.as_reference().ok());
                    let ready = id.and_then(|id| {
                        let form = self.load(id, resources)?;
                        if !self.has_text(&form, 0) {
                            return None;
                        }
                        let operations = merge(self.doc, form, resources)?;
                        forms.entry(id).or_insert_with(|| name.to_vec());
                        Some(operations)
                    });
                    known.insert(name.to_vec(), ready);
                }
                if let Some(Some(ready)) = known.get(name) {
                    output.extend(ready.iter().cloned());
                    changed = true;
                    if output.len() > self.opts.max_content_operations {
                        return None;
                    }
                    continue;
                }
            }
            output.push(op.clone());
        }
        Some(changed.then_some(output))
    }

    /// Lee un Form y lo envuelve con su matriz y su recorte. `None` si volcarlo
    /// podría cambiar lo que se ve o lo que significa.
    fn load(&mut self, id: ObjectId, page_resources: &Dictionary) -> Option<Form> {
        let (doc, opts) = (self.doc, self.opts);
        let object = Object::Reference(id);
        let stream = form_stream(doc, &object)?;
        let known: [&[u8]; 14] = [
            b"Type",
            b"Subtype",
            b"FormType",
            b"BBox",
            b"Matrix",
            b"Resources",
            b"Name",
            b"Length",
            b"Filter",
            b"DecodeParms",
            b"DL",
            b"LastModified",
            b"PieceInfo",
            b"Metadata",
        ];
        if stream
            .dict
            .iter()
            .any(|(key, _)| !known.contains(&&key[..]))
        {
            return None;
        }
        let [x0, y0, x1, y1] = numbers::<4>(doc, &stream.dict, b"BBox")?;
        let matrix = match stream.dict.has(b"Matrix") {
            true => Some(numbers::<6>(doc, &stream.dict, b"Matrix")?),
            false => None,
        };
        // Sin /Resources valen los de la página, con los mismos nombres.
        let resources = match stream.dict.has(b"Resources") {
            true => sub_dict(doc, &stream.dict, b"Resources")?.clone(),
            false => page_resources.clone(),
        };
        // Un espacio Default* cambia el color de todo lo que se pinte en su ámbito.
        if [&resources, page_resources].iter().any(|r| {
            sub_dict(doc, r, b"ColorSpace")
                .into_iter()
                .flatten()
                .any(|(name, _)| name.starts_with(b"Default"))
        }) {
            return None;
        }
        let cap = opts
            .max_decompressed_bytes
            .min(self.meter.remaining_bytes());
        let bytes = read_bounded(doc, stream, cap, self.meter).ok()?;
        self.meter.charge_bytes(bytes.len()).ok()?;
        let inner = Content::decode(&bytes).ok()?.operations;
        if inner.len() > opts.max_content_operations
            || !self_contained(doc, &inner, &resources, self.tagged)
        {
            return None;
        }
        let real = |values: &[f32]| values.iter().map(|v| Object::Real(*v)).collect();
        let mut operations = vec![Operation::new("q", vec![])];
        if let Some(matrix) = matrix {
            operations.push(Operation::new("cm", real(&matrix)));
        }
        let bbox = [x0.min(x1), y0.min(y1), (x1 - x0).abs(), (y1 - y0).abs()];
        operations.push(Operation::new("re", real(&bbox)));
        operations.push(Operation::new("W", vec![]));
        operations.push(Operation::new("n", vec![]));
        operations.extend(inner);
        operations.push(Operation::new("Q", vec![]));
        Some(Form {
            operations,
            resources,
        })
    }

    fn has_text(&mut self, form: &Form, depth: usize) -> bool {
        let mut seen = HashSet::new();
        form.operations.iter().any(|op| match op.operator.as_str() {
            "Tj" | "TJ" | "'" | "\"" => true,
            "Do" if depth < MAX_DEPTH => op
                .operands
                .first()
                .and_then(|o| {
                    entry(self.doc, &form.resources, "XObject", o.as_name().ok()?)?
                        .as_reference()
                        .ok()
                })
                .filter(|id| seen.insert(*id))
                .and_then(|id| self.load(id, &form.resources))
                .is_some_and(|nested| self.has_text(&nested, depth + 1)),
            _ => false,
        })
    }
}

fn path_open(operator: &str, open: bool) -> bool {
    match operator {
        "m" | "l" | "c" | "v" | "y" | "h" | "re" => true,
        "S" | "s" | "f" | "F" | "f*" | "B" | "B*" | "b" | "b*" | "n" => false,
        _ => open,
    }
}

fn form_stream<'a>(doc: &'a Document, value: &'a Object) -> Option<&'a Stream> {
    let stream = doc.dereference(value).ok()?.1.as_stream().ok()?;
    (stream.dict.get(b"Subtype").ok()?.as_name().ok()? == b"Form").then_some(stream)
}

fn sub_dict<'a>(doc: &'a Document, dict: &'a Dictionary, key: &[u8]) -> Option<&'a Dictionary> {
    doc.dereference(dict.get(key).ok()?).ok()?.1.as_dict().ok()
}

fn entry<'a>(
    doc: &'a Document,
    resources: &'a Dictionary,
    kind: &str,
    name: &[u8],
) -> Option<&'a Object> {
    sub_dict(doc, resources, kind.as_bytes())?.get(name).ok()
}

fn page_resources(doc: &Document, page_id: ObjectId) -> Option<Dictionary> {
    let mut seen = HashSet::new();
    let mut current = page_id;
    while seen.insert(current) {
        let node = doc.get_dictionary(current).ok()?;
        if node.has(b"Resources") {
            return sub_dict(doc, node, b"Resources").cloned();
        }
        current = node.get(b"Parent").ok()?.as_reference().ok()?;
    }
    None
}

fn numbers<const N: usize>(doc: &Document, dict: &Dictionary, key: &[u8]) -> Option<[f32; N]> {
    let values = doc
        .dereference(dict.get(key).ok()?)
        .ok()?
        .1
        .as_array()
        .ok()?;
    let values: Option<Vec<f32>> = values
        .iter()
        .map(|v| doc.dereference(v).ok()?.1.as_float().ok())
        .collect();
    let values: [f32; N] = values?.try_into().ok()?;
    values.iter().all(|v| v.is_finite()).then_some(values)
}

/// Categoría y posición del operando que nombra un recurso.
fn resource_operand(op: &Operation) -> Option<(&'static str, usize)> {
    let (kind, index) = match op.operator.as_str() {
        "Tf" => ("Font", 0),
        "Do" => ("XObject", 0),
        "gs" => ("ExtGState", 0),
        "cs" | "CS" => ("ColorSpace", 0),
        "sh" => ("Shading", 0),
        "scn" | "SCN" => ("Pattern", op.operands.len().checked_sub(1)?),
        "BDC" | "DP" => ("Properties", 1),
        _ => return None,
    };
    let name = op.operands.get(index)?.as_name().ok()?;
    (kind != "ColorSpace" || !DEVICE_SPACES.contains(&name)).then_some((kind, index))
}

/// Estado equilibrado, sólo operadores conocidos y todos los recursos presentes.
fn self_contained(
    doc: &Document,
    operations: &[Operation],
    resources: &Dictionary,
    tagged: bool,
) -> bool {
    const KNOWN: &str = " b B b* B* BDC BMC BT BX c cm CS cs d Do DP EMC ET EX f F f* G g gs h i j J K k \
        l m M MP n q Q re RG rg ri s S SC sc SCN scn sh T* Tc Td TD Tf Tj TJ TL Tm Tr Ts Tw Tz v w W W* y ' \" ";
    let (mut saved, mut marks) = (0usize, 0usize);
    let (mut text, mut path) = (false, false);
    for op in operations {
        if !KNOWN.contains(&format!(" {} ", op.operator)) {
            return false;
        }
        path = path_open(&op.operator, path);
        match op.operator.as_str() {
            "q" => saved += 1,
            "Q" if saved == 0 => return false,
            "Q" => saved -= 1,
            "BMC" | "BDC" => marks += 1,
            "EMC" if marks == 0 => return false,
            "EMC" => marks -= 1,
            "BT" | "ET" if text == (op.operator == "BT") => return false,
            "BT" | "ET" => text = !text,
            _ => {}
        }
        if let Some(Object::Dictionary(properties)) = op.operands.get(1) {
            if tagged && properties.has(b"MCID") {
                return false;
            }
        }
        let Some((kind, index)) = resource_operand(op) else {
            continue;
        };
        let name = op.operands[index].as_name().ok();
        let Some(value) = name.and_then(|name| entry(doc, resources, kind, name)) else {
            return false;
        };
        let Ok((_, target)) = doc.dereference(value) else {
            return false;
        };
        let has = |dict: &Dictionary, key: &[u8]| dict.has(key);
        let fits = match (kind, target) {
            ("Properties", Object::Dictionary(d)) => !(tagged && has(d, b"MCID")),
            // Sin recursos propios buscaría los nombres donde ya no están.
            ("Font", Object::Dictionary(d)) => {
                has(d, b"Resources")
                    || !matches!(d.get(b"Subtype"), Ok(Object::Name(n)) if n == b"Type3")
            }
            ("XObject", Object::Stream(s)) => {
                has(&s.dict, b"Resources")
                    || !matches!(s.dict.get(b"Subtype"), Ok(Object::Name(n)) if n == b"Form")
            }
            ("Properties" | "Font" | "XObject", _) => false,
            _ => true,
        };
        if !fits {
            return false;
        }
    }
    saved == 0 && marks == 0 && !text && !path
}

/// Añade a la página los recursos del Form, con otro nombre si ya está ocupado.
/// Las categorías de la página ya son diccionarios directos.
fn merge(doc: &Document, form: Form, page: &mut Dictionary) -> Option<Vec<Operation>> {
    let mut operations = form.operations;
    for op in &mut operations {
        let Some((kind, index)) = resource_operand(op) else {
            continue;
        };
        let name = op.operands[index].as_name().ok()?;
        let value = entry(doc, &form.resources, kind, name)?;
        if !page.has(kind.as_bytes()) {
            page.set(kind, Dictionary::new());
        }
        let target = page.get_mut(kind.as_bytes()).ok()?.as_dict_mut().ok()?;
        let mut free = name.to_vec();
        let mut suffix = 0;
        while target.get(&free).is_ok_and(|taken| taken != value) {
            suffix += 1;
            free = [name, format!("_{suffix}").as_bytes()].concat();
        }
        target.set(free.clone(), value.clone());
        op.operands[index] = Object::Name(free);
    }
    Some(operations)
}

#[cfg(test)]
mod tests {
    use lopdf::{dictionary, Dictionary, Document, Object, ObjectId};

    use crate::test_support::Fixture;
    use crate::{
        redact_text_regions, remove_text_glyphs, replace_text_glyphs, EditOptions,
        PageRedactionStatus, RemovalStatus, ResidualRisk, TextRegion, TextReplacement,
    };

    const SECRET: &[u8] = b"BT /F1 12 Tf 10 10 Td (4321) Tj 0 40 Td (keep) Tj ET";

    fn form_dict() -> Dictionary {
        dictionary! {
            "Type" => "XObject", "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 300.into(), 300.into()],
            "Matrix" => vec![1.into(), 0.into(), 0.into(), 1.into(), 100.into(), 200.into()],
            "Resources" => Fixture::default_resources(),
        }
    }

    /// La página usa /F1 con otra fuente: el volcado tiene que renombrar la del Form.
    fn resources(form: ObjectId) -> Dictionary {
        let courier =
            dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Courier" };
        dictionary! {
            "Font" => dictionary! { "F1" => courier },
            "XObject" => dictionary! { "Fm" => form },
        }
    }

    const PAGE: &[u8] = b"q /Fm Do Q BT /F1 12 Tf 10 700 Td (direct) Tj ET";

    fn add_page(fx: &mut Fixture, form: ObjectId, extra: Vec<(&str, Object)>) -> ObjectId {
        let content = fx.content_stream(dictionary! {}, PAGE);
        fx.add_page(content, Some(resources(form)), extra)
    }

    fn one_page(form: Dictionary, content: &[u8]) -> Vec<u8> {
        let mut fx = Fixture::new();
        let form = fx.content_stream(form, content);
        add_page(&mut fx, form, vec![]);
        fx.bytes()
    }

    /// El número secreto, en espacio de página: (10, 10) + la matriz del Form.
    fn region(page: u32) -> TextRegion {
        TextRegion {
            id: format!("r{page}"),
            page,
            x: 109.0,
            y: 208.0,
            width: 30.0,
            height: 12.0,
        }
    }

    fn contains(pdf: &[u8], needle: &[u8]) -> bool {
        let doc = Document::load_mem(pdf).unwrap();
        doc.objects.values().any(|object| match object {
            Object::Stream(stream) => {
                let bytes = stream
                    .decompressed_content()
                    .unwrap_or_else(|_| stream.content.clone());
                bytes.windows(needle.len()).any(|w| w == needle)
            }
            _ => false,
        })
    }

    fn origins(pdf: &[u8]) -> Vec<(u32, i64, i64)> {
        let doc = Document::load_mem(pdf).unwrap();
        crate::text_geometry::interpret_page_text(&doc, doc.get_pages()[&1])
            .unwrap()
            .glyphs
            .iter()
            .map(|g| {
                let round = |v: f64| (v * 100.0).round() as i64;
                (g.code, round(g.origin.0), round(g.origin.1))
            })
            .collect()
    }

    #[test]
    fn erases_text_inside_a_form() {
        let input = one_page(form_dict(), SECRET);
        let result = remove_text_glyphs(&input, &[region(0)]).unwrap();
        assert_eq!(result.regions[0].status, RemovalStatus::Removed);
        assert_eq!(result.regions[0].removed_glyphs, 4);
        assert!(result.residual_risks.is_empty() && result.inspection_gaps.is_empty());
        assert!(!contains(&result.output, b"4321"));
        assert!(contains(&result.output, b"keep") && contains(&result.output, b"direct"));
        let kept = origins(&result.output);
        // «keep» en (10, 50) + (100, 200); «direct» sigue con el paso fijo de Courier.
        assert_eq!(kept[0], (u32::from(b'k'), 11_000, 25_000));
        assert_eq!(kept[4], (u32::from(b'd'), 1_000, 70_000));
        assert_eq!(kept[5].1 - kept[4].1, 720);
    }

    #[test]
    fn contents_may_be_a_reference_to_an_array_but_not_a_broken_one() {
        for (broken, expected) in [
            (false, RemovalStatus::Removed),
            (true, RemovalStatus::SkippedUnsupportedText),
        ] {
            let mut fx = Fixture::new();
            let form = fx.content_stream(form_dict(), SECRET);
            let page = add_page(&mut fx, form, vec![]);
            let dict = fx.doc.get_dictionary(page).unwrap();
            let mut items = vec![dict.get(b"Contents").unwrap().clone()];
            if broken {
                items.push(Object::Null);
            }
            let array = fx.doc.add_object(items);
            let dict = fx.doc.get_dictionary_mut(page).unwrap();
            dict.set("Contents", array);
            let result = remove_text_glyphs(&fx.bytes(), &[region(0)]).unwrap();
            assert_eq!(result.regions[0].status, expected);
        }
    }

    #[test]
    fn erases_text_inside_a_nested_form() {
        let mut fx = Fixture::new();
        let mut inner_dict = form_dict();
        inner_dict.remove(b"Matrix");
        let inner = fx.content_stream(inner_dict, SECRET);
        let mut outer_dict = form_dict();
        outer_dict.set("Resources", resources(inner));
        let outer = fx.content_stream(outer_dict, b"q /Fm Do Q");
        add_page(&mut fx, outer, vec![]);
        let result = remove_text_glyphs(&fx.bytes(), &[region(0)]).unwrap();
        assert_eq!(result.regions[0].status, RemovalStatus::Removed);
        assert!(!contains(&result.output, b"4321"));
    }

    #[test]
    fn leaves_alone_what_would_not_draw_the_same() {
        let with = |key: &str, value: Object| {
            let mut dict = form_dict();
            dict.set(key, value);
            dict
        };
        let mut calibrated = Fixture::default_resources();
        calibrated.set("ColorSpace", dictionary! { "DefaultRGB" => "DeviceRGB" });
        let transparency = dictionary! { "S" => "Transparency" };
        for (name, dict, content) in [
            ("group", with("Group", transparency.into()), SECRET.to_vec()),
            (
                "layer",
                with("OC", Dictionary::new().into()),
                SECRET.to_vec(),
            ),
            (
                "structure",
                with("StructParents", 0.into()),
                SECRET.to_vec(),
            ),
            (
                "color",
                with("Resources", calibrated.into()),
                SECRET.to_vec(),
            ),
            ("bbox", with("BBox", Object::Null), SECRET.to_vec()),
            ("extra Q", form_dict(), [SECRET, b" Q"].concat()),
            ("open q", form_dict(), [b"q ", SECRET].concat()),
            ("open mark", form_dict(), [b"/P BMC ", SECRET].concat()),
            ("open path", form_dict(), [SECRET, b" 0 0 m"].concat()),
            ("no font", form_dict(), SECRET.to_vec().replace_font()),
            ("unknown", form_dict(), [SECRET, b" zz"].concat()),
        ] {
            let input = one_page(dict, &content);
            let result = remove_text_glyphs(&input, &[region(0)]).unwrap();
            assert_eq!(
                result.regions[0].status,
                RemovalStatus::SkippedUnsupportedText,
                "{name}"
            );
            assert_eq!(result.output, input, "{name}");
        }
    }

    trait ReplaceFont {
        fn replace_font(self) -> Vec<u8>;
    }
    impl ReplaceFont for Vec<u8> {
        fn replace_font(self) -> Vec<u8> {
            String::from_utf8(self)
                .unwrap()
                .replace("/F1", "/F9")
                .into()
        }
    }

    #[test]
    fn marks_only_block_a_page_with_structure() {
        let content = [b"/P <</MCID 0>> BDC ", SECRET, b" EMC"].concat();
        for (extra, expected) in [
            (vec![], RemovalStatus::Removed),
            (
                vec![("StructParents", 0.into())],
                RemovalStatus::SkippedUnsupportedText,
            ),
        ] {
            let mut fx = Fixture::new();
            let form = fx.content_stream(form_dict(), &content);
            add_page(&mut fx, form, extra);
            let result = remove_text_glyphs(&fx.bytes(), &[region(0)]).unwrap();
            assert_eq!(result.regions[0].status, expected);
        }
    }

    #[test]
    fn a_form_used_by_another_page_is_reported_and_kept_there() {
        let mut fx = Fixture::new();
        let form = fx.content_stream(form_dict(), SECRET);
        add_page(&mut fx, form, vec![]);
        add_page(&mut fx, form, vec![]);
        let input = fx.bytes();

        let result = remove_text_glyphs(&input, &[region(0)]).unwrap();
        assert_eq!(result.regions[0].status, RemovalStatus::Removed);
        assert!(contains(&result.output, b"4321"));
        assert!(result.residual_risks.contains(&ResidualRisk::FormXObject {
            page: 0,
            name: "Fm".into()
        }));

        // La censura no puede prometer nada mientras quede la copia.
        for regions in [vec![region(0)], vec![region(0), region(1)]] {
            let result = redact_text_regions(&input, &regions).unwrap();
            assert!(result
                .pages
                .iter()
                .all(|p| p.status == PageRedactionStatus::NeedsRaster));
            assert_eq!(result.output, input);
        }
    }

    #[test]
    fn redacts_text_inside_a_form_and_leaves_rejected_pages_untouched() {
        let mut fx = Fixture::new();
        let good = fx.content_stream(form_dict(), SECRET);
        add_page(&mut fx, good, vec![]);
        // Una curva dentro de la zona obliga a rasterizar esta otra.
        let curve = b"BT /F1 12 Tf 10 10 Td (8765) Tj ET 5 5 m 10 20 20 20 30 10 c S";
        let bad = fx.content_stream(form_dict(), curve);
        let bad_page = add_page(&mut fx, bad, vec![]);
        let result = redact_text_regions(&fx.bytes(), &[region(0), region(1)]).unwrap();
        assert_eq!(result.pages[0].status, PageRedactionStatus::Redacted);
        assert_eq!(result.pages[1].status, PageRedactionStatus::NeedsRaster);
        assert!(!contains(&result.output, b"4321"));
        let doc = Document::load_mem(&result.output).unwrap();
        assert_eq!(
            doc.get_page_content(doc.get_pages()[&2]).unwrap(),
            fx.doc.get_page_content(bad_page).unwrap()
        );
    }

    #[test]
    fn replaces_text_inside_a_form() {
        let input = one_page(form_dict(), SECRET);
        let replacement = TextReplacement {
            region: region(0),
            new_text: "1234".into(),
            expected_text: Some("4321".into()),
        };
        let result = replace_text_glyphs(&input, &[replacement], &EditOptions::default()).unwrap();
        assert!(result.modified, "{:?}", result.replacements);
        assert!(contains(&result.output, b"1234") && !contains(&result.output, b"4321"));
        assert!(result.residual_risks.is_empty());
    }

    #[test]
    fn a_form_bomb_is_given_up_quickly() {
        let mut fx = Fixture::new();
        let mut form = fx.content_stream(form_dict(), SECRET);
        for _ in 0..9 {
            let mut dict = form_dict();
            dict.set("Resources", resources(form));
            form = fx.content_stream(dict, "/Fm Do ".repeat(20).as_bytes());
        }
        // Y uno que se dibuja a sí mismo.
        let own = fx.doc.new_object_id();
        let mut dict = form_dict();
        dict.set("Resources", resources(own));
        let stream = lopdf::Stream::new(dict, b"/Fm Do /Fm Do BT ET".to_vec());
        fx.doc.objects.insert(own, stream.into());
        add_page(&mut fx, form, vec![]);
        add_page(&mut fx, own, vec![]);
        let input = fx.bytes();
        let start = std::time::Instant::now();
        let result = remove_text_glyphs(&input, &[region(0), region(1)]).unwrap();
        assert!(!result.modified);
        assert!(start.elapsed().as_secs() < 20);
    }
}
