//! Mapeo código a Unicode de las fuentes (ToUnicode y codificaciones simples).

use super::*;

pub(super) fn font_definitions(
    doc: &Document,
    page_id: ObjectId,
) -> Result<HashMap<Vec<u8>, FontDefinition>, EditError> {
    let fonts = doc
        .get_page_fonts(page_id)
        .map_err(|e| EditError::Parse(e.to_string()))?;
    let mut output = HashMap::new();
    for (name, dict) in fonts {
        let code_len = if dict
            .get(b"Subtype")
            .and_then(Object::as_name)
            .is_ok_and(|subtype| subtype == b"Type0")
        {
            2
        } else {
            1
        };
        let mut mapping = HashMap::new();
        if let Ok(tounicode) = dict.get(b"ToUnicode") {
            if let Ok((_, Object::Stream(stream))) = doc.dereference(tounicode) {
                let content = stream
                    .decompressed_content()
                    .unwrap_or_else(|_| stream.content.clone());
                mapping = parse_tounicode(&content);
            }
        }
        let has_declared_encoding = dict.get(b"Encoding").is_ok();
        if mapping.is_empty()
            && code_len == 1
            && !(is_symbolic_font(doc, dict) && !has_declared_encoding)
        {
            mapping = simple_mapping(doc, dict);
        }
        let key = font_key(doc, page_id, &name);
        output.insert(name, FontDefinition { key, mapping });
    }
    Ok(output)
}

/// Objeto que define la fuente `name` de la página, con la misma precedencia que
/// `get_page_fonts`. No sirve la dirección del diccionario: al reemplazar texto
/// se insertan y borran objetos, y otra fuente puede ocupar ese lugar.
fn font_key(doc: &Document, page_id: ObjectId, name: &[u8]) -> FontKey {
    let (inline, ids) = doc.get_page_resources(page_id).unwrap_or_default();
    let inherited = ids
        .into_iter()
        .filter_map(|id| Some((id, doc.get_dictionary(id).ok()?)));
    for (owner, resources) in inline.map(|d| (page_id, d)).into_iter().chain(inherited) {
        let (owner, fonts) = match resources.get(b"Font") {
            Ok(Object::Reference(id)) => (*id, doc.get_dictionary(*id).ok()),
            Ok(Object::Dictionary(fonts)) => (owner, Some(fonts)),
            _ => continue,
        };
        match fonts.and_then(|fonts| fonts.get(name).ok()) {
            Some(Object::Reference(id)) if doc.get_dictionary(*id).is_ok() => {
                return (*id, Vec::new())
            }
            Some(Object::Dictionary(_)) => return (owner, name.to_vec()),
            _ => {}
        }
    }
    (page_id, name.to_vec())
}

pub(super) fn is_symbolic_font(doc: &Document, dict: &lopdf::Dictionary) -> bool {
    let Some(descriptor) = dict
        .get(b"FontDescriptor")
        .ok()
        .and_then(|object| doc.dereference(object).ok().map(|(_, value)| value))
        .and_then(|object| object.as_dict().ok())
    else {
        return false;
    };
    descriptor
        .get(b"Flags")
        .ok()
        .and_then(|object| object.as_i64().ok())
        .is_some_and(|flags| flags & 4 != 0)
}

pub(crate) fn parse_tounicode(data: &[u8]) -> HashMap<Vec<u8>, String> {
    let tokens = cmap_tokens(data);
    let mut output = HashMap::new();
    let mut index = 0;
    // Un rango como <00000000> <FFFFFFFF> no puede agotar tiempo ni memoria.
    let mut steps = 1usize << 20;
    while index < tokens.len() {
        let Some(Tok::Word(word)) = tokens.get(index) else {
            index += 1;
            continue;
        };
        if word == "beginbfchar" {
            index += 1;
            while index + 1 < tokens.len() && !is_word(&tokens[index], "endbfchar") {
                if let (Some(src), Some(dst)) = (hex(&tokens[index]), hex(&tokens[index + 1])) {
                    if let Some(text) = utf16(dst) {
                        output.insert(src, text);
                    }
                    index += 2;
                } else {
                    index += 1;
                }
            }
        } else if word == "beginbfrange" {
            index += 1;
            while index + 2 < tokens.len() && !is_word(&tokens[index], "endbfrange") {
                let (Some(low), Some(high)) = (hex(&tokens[index]), hex(&tokens[index + 1])) else {
                    index += 1;
                    continue;
                };
                let start = index + 2;
                if matches!(tokens.get(start), Some(Tok::LBracket)) {
                    let mut code = number_from_bytes(&low);
                    let end = number_from_bytes(&high);
                    let mut cursor = start + 1;
                    while cursor < tokens.len() && !matches!(tokens[cursor], Tok::RBracket) {
                        if let Some(dst) = hex(&tokens[cursor]) {
                            if code <= end {
                                if let Some(text) = utf16(dst) {
                                    output.insert(bytes_from_number(code, low.len()), text);
                                }
                                code += 1;
                            }
                        }
                        cursor += 1;
                    }
                    index = cursor + 1;
                } else if let Some(dst) = tokens.get(start).and_then(hex) {
                    let end = number_from_bytes(&high);
                    let mut code = number_from_bytes(&low);
                    let base = utf16(dst);
                    while code <= end && steps > 0 {
                        steps -= 1;
                        if let Some(text) = base.as_ref().and_then(|text| {
                            increment_last_scalar(text, code - number_from_bytes(&low))
                        }) {
                            output.insert(bytes_from_number(code, low.len()), text);
                        }
                        code += 1;
                    }
                    index += 3;
                } else {
                    index += 1;
                }
            }
        } else {
            index += 1;
        }
    }
    output
}

#[derive(Debug)]
pub(super) enum Tok {
    Word(String),
    Hex(Vec<u8>),
    LBracket,
    RBracket,
}

pub(super) fn cmap_tokens(data: &[u8]) -> Vec<Tok> {
    let mut out = Vec::new();
    let mut index = 0;
    while index < data.len() {
        match data[index] {
            b'<' if data.get(index + 1) == Some(&b'<') => index += 2,
            b'<' if data.get(index + 1) != Some(&b'<') => {
                let start = index + 1;
                index = start;
                while index < data.len() && data[index] != b'>' {
                    index += 1;
                }
                if let Ok(bytes) = hex_decode(&data[start..index]) {
                    out.push(Tok::Hex(bytes));
                }
                index = index.saturating_add(1);
            }
            b'[' => {
                out.push(Tok::LBracket);
                index += 1;
            }
            b']' => {
                out.push(Tok::RBracket);
                index += 1;
            }
            byte if byte.is_ascii_whitespace() => index += 1,
            _ => {
                let start = index;
                while index < data.len()
                    && !data[index].is_ascii_whitespace()
                    && !matches!(data[index], b'[' | b']' | b'<')
                {
                    index += 1;
                }
                out.push(Tok::Word(
                    String::from_utf8_lossy(&data[start..index]).into_owned(),
                ));
            }
        }
    }
    out
}

pub(super) fn hex_decode(bytes: &[u8]) -> Result<Vec<u8>, ()> {
    let mut nibbles = bytes
        .iter()
        .copied()
        .filter(|b| !b.is_ascii_whitespace())
        .collect::<Vec<_>>();
    if nibbles.len() % 2 == 1 {
        nibbles.push(b'0');
    }
    let mut out = Vec::with_capacity(nibbles.len() / 2);
    for pair in nibbles.chunks_exact(2) {
        let hi = (pair[0] as char).to_digit(16).ok_or(())?;
        let lo = (pair[1] as char).to_digit(16).ok_or(())?;
        out.push(((hi << 4) | lo) as u8);
    }
    Ok(out)
}

pub(super) fn hex(token: &Tok) -> Option<Vec<u8>> {
    match token {
        Tok::Hex(bytes) => Some(bytes.clone()),
        _ => None,
    }
}

pub(super) fn is_word(token: &Tok, word: &str) -> bool {
    matches!(token, Tok::Word(value) if value == word)
}

pub(super) fn utf16(bytes: Vec<u8>) -> Option<String> {
    if !bytes.len().is_multiple_of(2) {
        return None;
    }
    let values = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_be_bytes([pair[0], pair[1]]));
    Some(char::decode_utf16(values).filter_map(Result::ok).collect())
}

pub(super) fn increment_last_scalar(text: &str, delta: u32) -> Option<String> {
    let mut chars = text.chars().collect::<Vec<_>>();
    let last = chars.pop()? as u32;
    chars.push(char::from_u32(last.checked_add(delta)?)?);
    Some(chars.into_iter().collect())
}

pub(super) fn number_from_bytes(bytes: &[u8]) -> u32 {
    bytes
        .iter()
        .fold(0u32, |value, byte| (value << 8) | u32::from(*byte))
}

pub(super) fn bytes_from_number(mut number: u32, len: usize) -> Vec<u8> {
    let mut out = vec![0; len];
    for byte in out.iter_mut().rev() {
        *byte = number as u8;
        number >>= 8;
    }
    out
}

pub(super) fn simple_mapping(doc: &Document, dict: &lopdf::Dictionary) -> HashMap<Vec<u8>, String> {
    let encoding = dict
        .get(b"Encoding")
        .ok()
        .and_then(|object| doc.dereference(object).ok().map(|(_, value)| value));
    let name: &[u8] = match encoding {
        Some(Object::Name(name)) => name,
        Some(Object::Dictionary(dict)) => dict
            .get(b"BaseEncoding")
            .ok()
            .and_then(|object| object.as_name().ok())
            .unwrap_or(b"StandardEncoding"),
        _ => b"StandardEncoding",
    };
    let mut mapping = HashMap::new();
    for code in 0u16..=255 {
        let ch = match name {
            b"WinAnsiEncoding" => winansi(code as u8),
            b"MacRomanEncoding" => macroman(code as u8),
            _ => standard(code as u8),
        };
        if let Some(ch) = ch {
            mapping.insert(vec![code as u8], ch.to_string());
        }
    }
    if let Some(Object::Dictionary(dict)) = encoding {
        if let Ok(Object::Array(items)) = dict.get(b"Differences") {
            let mut code = None;
            for item in items {
                match item {
                    Object::Integer(value) => code = (*value).try_into().ok(),
                    Object::Name(name) => {
                        if let Some(current) = code {
                            if let Some(ch) = glyph_name_char(name) {
                                mapping.insert(vec![current], ch.to_string());
                            }
                            code = current.checked_add(1);
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    mapping
}

pub(super) fn winansi(code: u8) -> Option<char> {
    if code.is_ascii() && code >= 0x20 {
        return Some(code as char);
    }
    const EXTRA: &[(u8, char)] = &[
        (0x80, '€'),
        (0x82, '‚'),
        (0x83, 'ƒ'),
        (0x84, '„'),
        (0x85, '…'),
        (0x86, '†'),
        (0x87, '‡'),
        (0x89, '‰'),
        (0x8a, 'Š'),
        (0x8b, '‹'),
        (0x8c, 'Œ'),
        (0x8e, 'Ž'),
        (0x91, '‘'),
        (0x92, '’'),
        (0x93, '“'),
        (0x94, '”'),
        (0x95, '•'),
        (0x96, '–'),
        (0x97, '—'),
        (0x98, '˜'),
        (0x99, '™'),
        (0x9a, 'š'),
        (0x9b, '›'),
        (0x9c, 'œ'),
        (0x9e, 'ž'),
        (0x9f, 'Ÿ'),
    ];
    EXTRA
        .iter()
        .find_map(|(value, ch)| (*value == code).then_some(*ch))
        .or_else(|| (code >= 0xa0).then_some(code as char))
}

pub(super) fn macroman(code: u8) -> Option<char> {
    if code.is_ascii() && code >= 0x20 {
        return Some(code as char);
    }
    const MAC_ROMAN: &str =
        "ÄÅÇÉÑÖÜáàâäãåçéèêëíìîïñóòôöõúùûü†°¢£§•¶ß®©™´¨≠ÆØ∞±≤≥¥µ∂ΣΠπ∫ªºΩæø¿¡¬√ƒ≈∆«»… ÀÃÕŒœ–—“”‘’÷◊ÿŸ⁄€‹›ﬁﬂ‡·‚„‰ÂÊÁËÈÍÎÏÌÓÔÒÚÛÙıˆ˜¯˘˙˚¸˝˛ˇ";
    MAC_ROMAN
        .chars()
        .nth(usize::from(code.saturating_sub(0x80)))
}

pub(super) fn standard(code: u8) -> Option<char> {
    if code.is_ascii() && code >= 0x20 {
        Some(code as char)
    } else {
        None
    }
}

pub(super) fn glyph_name_char(name: &[u8]) -> Option<char> {
    let value = String::from_utf8_lossy(name);
    if value.len() == 1 {
        return value.chars().next();
    }
    match value.as_ref() {
        "space" => Some(' '),
        "zero" => Some('0'),
        "one" => Some('1'),
        "two" => Some('2'),
        "three" => Some('3'),
        "four" => Some('4'),
        "five" => Some('5'),
        "six" => Some('6'),
        "seven" => Some('7'),
        "eight" => Some('8'),
        "nine" => Some('9'),
        "hyphen" => Some('-'),
        "period" => Some('.'),
        "comma" => Some(','),
        "slash" => Some('/'),
        "colon" => Some(':'),
        "semicolon" => Some(';'),
        "question" => Some('?'),
        "exclam" => Some('!'),
        "Aacute" => Some('Á'),
        "aacute" => Some('á'),
        "Eacute" => Some('É'),
        "eacute" => Some('é'),
        "Iacute" => Some('Í'),
        "iacute" => Some('í'),
        "Oacute" => Some('Ó'),
        "oacute" => Some('ó'),
        "Uacute" => Some('Ú'),
        "uacute" => Some('ú'),
        "Ntilde" => Some('Ñ'),
        "ntilde" => Some('ñ'),
        _ => None,
    }
}
