//! Resolución acotada de recursos y comprobación conservadora de usos.
use super::{parser, Failure};
use crate::{options::BudgetMeter, stream_read::read_stream_bounded, EditOptions};
use lopdf::{Dictionary, Document, Object, ObjectId, Stream};
use std::collections::{HashMap, HashSet};

pub(super) fn resolve<'a>(
    doc: &'a Document,
    mut value: &'a Object,
    meter: &mut BudgetMeter,
) -> Result<(Option<ObjectId>, &'a Object), Failure> {
    let mut seen = HashSet::new();
    let mut last = None;
    while let Object::Reference(id) = value {
        meter.check_depth(seen.len())?;
        meter.touch_object()?;
        if !seen.insert(*id) {
            return Err(Failure::Content);
        }
        last = Some(*id);
        value = doc.objects.get(id).ok_or(Failure::Content)?;
    }
    Ok((last, value))
}

pub(super) fn page_resources<'a>(
    doc: &'a Document,
    mut page: ObjectId,
    meter: &mut BudgetMeter,
) -> Result<Option<&'a Dictionary>, Failure> {
    let mut seen = HashSet::new();
    loop {
        meter.check_depth(seen.len())?;
        meter.touch_object()?;
        if !seen.insert(page) {
            return Err(Failure::Content);
        }
        let dict = doc.get_dictionary(page).map_err(|_| Failure::Content)?;
        if let Ok(resources) = dict.get(b"Resources") {
            return resolve(doc, resources, meter)?
                .1
                .as_dict()
                .map(Some)
                .map_err(|_| Failure::Content);
        }
        match dict.get(b"Parent") {
            Ok(Object::Reference(id)) => page = *id,
            Err(_) => return Ok(None),
            _ => return Err(Failure::Content),
        }
    }
}

pub(super) fn xobject<'a>(
    doc: &'a Document,
    resources: Option<&'a Dictionary>,
    name: &[u8],
    meter: &mut BudgetMeter,
) -> Result<(ObjectId, &'a Stream), Failure> {
    let dict = resources
        .ok_or(Failure::Content)?
        .get(b"XObject")
        .map_err(|_| Failure::Content)?;
    let dict = resolve(doc, dict, meter)?
        .1
        .as_dict()
        .map_err(|_| Failure::Content)?;
    let (id, object) = resolve(doc, dict.get(name).map_err(|_| Failure::Content)?, meter)?;
    Ok((
        id.ok_or(Failure::Content)?,
        object.as_stream().map_err(|_| Failure::Content)?,
    ))
}

struct Uses<'a> {
    doc: &'a Document,
    opts: &'a EditOptions,
    meter: &'a mut BudgetMeter,
    used: HashSet<ObjectId>,
    inline: HashSet<Vec<u8>>,
    seen: HashSet<(ObjectId, usize)>,
    forms: HashSet<ObjectId>,
}

impl<'a> Uses<'a> {
    fn scan(
        &mut self,
        raw: &[u8],
        resources: Option<&'a Dictionary>,
        depth: usize,
    ) -> Result<(), Failure> {
        self.meter.check_depth(depth)?;
        for invocation in parser::parse(raw, self.opts, self.meter)?.invocations {
            let Some(name) = invocation.name else {
                self.inline.insert(raw[invocation.span].to_vec());
                continue;
            };
            let (id, stream) = xobject(self.doc, resources, &name, self.meter)?;
            match stream.dict.get(b"Subtype").and_then(Object::as_name) {
                Ok(b"Image") => {
                    self.used.insert(id);
                }
                Ok(b"Form") => {
                    self.forms.insert(id);
                    let own = match stream.dict.get(b"Resources") {
                        Ok(object) => Some(
                            resolve(self.doc, object, self.meter)?
                                .1
                                .as_dict()
                                .map_err(|_| Failure::Content)?,
                        ),
                        Err(_) => resources,
                    };
                    let context = own.map_or(0, |d| d as *const Dictionary as usize);
                    if !self.seen.insert((id, context)) {
                        continue;
                    }
                    let raw = read_stream_bounded(
                        self.doc,
                        id,
                        self.opts
                            .max_decompressed_bytes
                            .min(self.meter.remaining_bytes()),
                        self.meter,
                    )?;
                    self.meter.charge_bytes(raw.len())?;
                    self.scan(&raw, own, depth + 1)?;
                }
                _ => return Err(Failure::Content),
            }
        }
        Ok(())
    }
}

fn used_images(
    doc: &Document,
    opts: &EditOptions,
    meter: &mut BudgetMeter,
) -> Result<(HashSet<ObjectId>, HashSet<Vec<u8>>), Failure> {
    let mut uses = Uses {
        doc,
        opts,
        meter,
        used: HashSet::new(),
        inline: HashSet::new(),
        seen: HashSet::new(),
        forms: HashSet::new(),
    };
    for (_, id) in doc.get_pages() {
        let raw = super::content::read(doc, id, opts, uses.meter)?;
        let resources = page_resources(doc, id, uses.meter)?;
        uses.scan(&raw, resources, 0)?;
    }
    // También revisa Forms fuera del camino de pintado directo (p.ej. AP).
    for (&id, object) in &doc.objects {
        uses.meter.touch_object()?;
        let Object::Stream(stream) = object else {
            continue;
        };
        if matches!(
            stream.dict.get(b"Subtype").and_then(Object::as_name),
            Ok(b"Form")
        ) {
            if uses.forms.contains(&id) {
                continue;
            }
            let resources = match stream.dict.get(b"Resources") {
                Ok(value) => Some(
                    resolve(doc, value, uses.meter)?
                        .1
                        .as_dict()
                        .map_err(|_| Failure::Content)?,
                ),
                Err(_) => None,
            };
            let raw = read_stream_bounded(
                doc,
                id,
                opts.max_decompressed_bytes
                    .min(uses.meter.remaining_bytes()),
                uses.meter,
            )?;
            uses.meter.charge_bytes(raw.len())?;
            uses.scan(&raw, resources, 0)?;
        }
    }
    // Esas superficies tienen contextos de recursos distintos. Si existen,
    // se conserva la imagen antes que afirmar una eliminación no verificada.
    if doc.objects.values().any(unsupported_surface) {
        return Err(Failure::Content);
    }
    Ok((uses.used, uses.inline))
}

fn references(object: &Object, target: ObjectId) -> bool {
    match object {
        Object::Reference(id) => *id == target,
        Object::Array(items) => items.iter().any(|v| references(v, target)),
        Object::Dictionary(dict) => dict.iter().any(|(_, v)| references(v, target)),
        Object::Stream(stream) => stream.dict.iter().any(|(_, v)| references(v, target)),
        _ => false,
    }
}

fn unsupported_surface(object: &Object) -> bool {
    let dict = match object {
        Object::Dictionary(d) => d,
        Object::Stream(s) => {
            if s.dict.has(b"Resources")
                && !matches!(
                    s.dict.get(b"Subtype").and_then(Object::as_name),
                    Ok(b"Form" | b"Image")
                )
            {
                return true;
            }
            &s.dict
        }
        Object::Array(items) => return items.iter().any(unsupported_surface),
        _ => return false,
    };
    dict.has(b"PatternType")
        || dict.has(b"CharProcs")
        || matches!(
            dict.get(b"Subtype").and_then(Object::as_name),
            Ok(b"Type3" | b"PS")
        )
        || dict.iter().any(|(_, value)| unsupported_surface(value))
}

// Recoge las ubicaciones de /XObject sin confundirlas con otros diccionarios.
fn maps<'a>(
    doc: &'a Document,
    object: &'a Object,
    indirect: &mut HashSet<ObjectId>,
    aliases: &mut HashMap<ObjectId, ObjectId>,
    meter: &mut BudgetMeter,
    depth: usize,
) -> Result<(), Failure> {
    meter.check_depth(depth)?;
    let dict = match object {
        Object::Dictionary(d) => d,
        Object::Stream(s) => &s.dict,
        Object::Array(a) => {
            for item in a {
                maps(doc, item, indirect, aliases, meter, depth + 1)?;
            }
            return Ok(());
        }
        _ => return Ok(()),
    };
    if let Ok(value) = dict.get(b"XObject") {
        let (id, map) = resolve(doc, value, meter)?;
        if let Some(id) = id {
            indirect.insert(id);
        }
        for (_, entry) in map.as_dict().map_err(|_| Failure::Content)?.iter() {
            if let Object::Reference(source) = entry {
                if let (Some(target), _) = resolve(doc, entry, meter)? {
                    aliases.insert(*source, target);
                }
            }
        }
    }
    for (_, value) in dict.iter() {
        maps(doc, value, indirect, aliases, meter, depth + 1)?;
    }
    Ok(())
}

fn clean_map(
    dict: &mut Dictionary,
    candidates: &HashSet<ObjectId>,
    aliases: &HashMap<ObjectId, ObjectId>,
) {
    let names: Vec<_> = dict
        .iter()
        .filter_map(|(name, value)| {
            let id = value.as_reference().ok()?;
            candidates
                .contains(aliases.get(&id).unwrap_or(&id))
                .then(|| name.clone())
        })
        .collect();
    for name in names {
        dict.remove(&name);
    }
}
fn clean_direct(
    object: &mut Object,
    candidates: &HashSet<ObjectId>,
    aliases: &HashMap<ObjectId, ObjectId>,
) {
    let dict = match object {
        Object::Dictionary(d) => d,
        Object::Stream(s) => &mut s.dict,
        Object::Array(a) => {
            for v in a {
                clean_direct(v, candidates, aliases);
            }
            return;
        }
        _ => return,
    };
    if let Ok(Object::Dictionary(map)) = dict.get_mut(b"XObject") {
        clean_map(map, candidates, aliases);
    }
    for (_, v) in dict.iter_mut() {
        clean_direct(v, candidates, aliases);
    }
}

pub(super) fn remove_unused_images(
    doc: &mut Document,
    candidates: &HashSet<ObjectId>,
    inspect_inline: bool,
    opts: &EditOptions,
    meter: &mut BudgetMeter,
) -> (HashSet<ObjectId>, Option<HashSet<Vec<u8>>>) {
    let mut removed: HashSet<_> = candidates
        .iter()
        .filter(|id| !doc.objects.contains_key(id))
        .copied()
        .collect();
    if candidates.is_empty() && !inspect_inline {
        return (removed, None);
    }
    let Ok((used, inline)) = used_images(doc, opts, meter) else {
        return (removed, None);
    };
    let unused: HashSet<_> = candidates.difference(&used).copied().collect();
    let mut indirect = HashSet::new();
    let mut aliases = HashMap::new();
    for object in doc.objects.values() {
        if maps(doc, object, &mut indirect, &mut aliases, meter, 0).is_err() {
            return (removed, Some(inline));
        }
    }
    for (id, object) in &mut doc.objects {
        if indirect.contains(id) {
            if let Ok(map) = object.as_dict_mut() {
                clean_map(map, &unused, &aliases);
            }
        }
        clean_direct(object, &unused, &aliases);
    }
    // Podar ahora retira cadenas de aliases y dependencias ya huérfanas.
    // Conservamos temporalmente las imágenes candidatas para que su borrado
    // sea explícito y comprobable con la prueba de mutación.
    let images: Vec<_> = unused
        .iter()
        .filter_map(|id| doc.objects.get(id).map(|o| (*id, o.clone())))
        .collect();
    doc.prune_objects();
    for (id, image) in images {
        doc.objects.entry(id).or_insert(image);
    }
    for id in unused {
        if !doc.objects.values().any(|o| references(o, id))
            && !references(&Object::Dictionary(doc.trailer.clone()), id)
        {
            doc.objects.remove(&id);
            removed.insert(id);
        }
    }
    (removed, Some(inline))
}
