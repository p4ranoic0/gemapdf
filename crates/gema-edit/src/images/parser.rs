//! Tokenización con rangos: nunca se recodifican los operadores ajenos.
use std::ops::Range;

use lopdf::{content::Content, Dictionary, Object};

use super::{
    clipping::{ImageClip, Tracker},
    geometry::Affine,
    Failure,
};
use crate::{options::BudgetMeter, EditOptions};

pub(crate) struct Invocation {
    pub span: Range<usize>,
    pub name: Option<Vec<u8>>,
    pub ctm: Affine,
    pub(super) clip: ImageClip,
    /// Diccionario y datos, sin `EI`, si la imagen es inline.
    pub inline: Option<(Dictionary, Range<usize>)>,
}

pub(crate) struct Parsed {
    // Incluye todos los Do: el llamador resuelve Image frente a Form.
    pub invocations: Vec<Invocation>,
}

fn ws(b: u8) -> bool {
    matches!(b, 0 | 9 | 10 | 12 | 13 | 32)
}
fn delim(b: u8) -> bool {
    b"()<>[]{}/%".contains(&b)
}

fn skip(data: &[u8], mut i: usize) -> usize {
    loop {
        while data.get(i).is_some_and(|b| ws(*b)) {
            i += 1;
        }
        if data.get(i) != Some(&b'%') {
            return i;
        }
        while data.get(i).is_some_and(|b| !matches!(b, b'\r' | b'\n')) {
            i += 1;
        }
    }
}

// Un objeto compuesto ocupa un solo token. El límite evita recursión hostil.
fn token(data: &[u8], start: usize, depth: usize) -> Result<(usize, bool), Failure> {
    if depth > 32 {
        return Err(Failure::Content);
    }
    let first = *data.get(start).ok_or(Failure::Content)?;
    let mut i = start + 1;
    match first {
        b'(' => {
            let mut nest = 1usize;
            while nest > 0 {
                match *data.get(i).ok_or(Failure::Content)? {
                    b'\\' => {
                        i += 1;
                        data.get(i).ok_or(Failure::Content)?;
                    }
                    b'(' => nest += 1,
                    b')' => nest -= 1,
                    _ => {}
                }
                i += 1;
            }
            Ok((i, true))
        }
        b'[' | b'<' if first == b'[' || data.get(i) == Some(&b'<') => {
            let dict = first == b'<';
            if dict {
                i += 1;
            }
            loop {
                i = skip(data, i);
                if (!dict && data.get(i) == Some(&b']'))
                    || (dict && data.get(i..i + 2) == Some(b">>"))
                {
                    return Ok((i + if dict { 2 } else { 1 }, true));
                }
                let (end, _) = token(data, i, depth + 1)?;
                i = end;
            }
        }
        b'<' => loop {
            match data.get(i) {
                Some(b'>') => return Ok((i + 1, true)),
                Some(b) if ws(*b) || b.is_ascii_hexdigit() => i += 1,
                _ => return Err(Failure::Content),
            }
        },
        b')' | b']' | b'>' | b'{' | b'}' => Err(Failure::Content),
        _ => {
            while data.get(i).is_some_and(|b| !ws(*b) && !delim(*b)) {
                i += 1;
            }
            let raw = &data[start..i];
            let operand = first == b'/'
                || matches!(raw, b"true" | b"false" | b"null")
                || number(raw).is_some();
            Ok((i, operand))
        }
    }
}

fn number(raw: &[u8]) -> Option<f64> {
    let body = if matches!(raw.first(), Some(b'+' | b'-')) {
        &raw[1..]
    } else {
        raw
    };
    if !body.iter().any(u8::is_ascii_digit)
        || body.iter().any(|b| !b.is_ascii_digit() && *b != b'.')
        || body.iter().filter(|b| **b == b'.').count() > 1
    {
        return None;
    }
    let value: f64 = std::str::from_utf8(raw).ok()?.parse().ok()?;
    value.is_finite().then_some(value)
}

// Marcadores JPEG: respeta longitudes de APP/COM y los escapes de entropía,
// de modo que un thumbnail con EOI dentro de APP no cierre la imagen inline.
fn jpeg_size(data: &[u8]) -> Result<usize, Failure> {
    if !data.starts_with(&[255, 216]) {
        return Err(Failure::Content);
    }
    let mut i = 2;
    let mut entropy = false;
    loop {
        if entropy {
            while data.get(i).is_some_and(|b| *b != 255) {
                i += 1;
            }
        }
        if data.get(i) != Some(&255) {
            return Err(Failure::Content);
        }
        while data.get(i) == Some(&255) {
            i += 1;
        }
        let marker = *data.get(i).ok_or(Failure::Content)?;
        i += 1;
        match marker {
            0 if entropy => continue,
            0xD0..=0xD7 if entropy => continue,
            0xD9 => return Ok(i),
            0 | 0xD8 => return Err(Failure::Content),
            1 => continue,
            _ => {
                let bytes = data.get(i..i + 2).ok_or(Failure::Content)?;
                let len = usize::from(u16::from_be_bytes([bytes[0], bytes[1]]));
                if len < 2 {
                    return Err(Failure::Content);
                }
                i = i
                    .checked_add(len)
                    .filter(|n| *n <= data.len())
                    .ok_or(Failure::Content)?;
                // DNL puede aparecer entre datos de entropía.
                entropy = marker == 0xDA || (entropy && marker == 0xDC);
            }
        }
    }
}

fn dict_value<'a>(dict: &'a Dictionary, short: &[u8], long: &[u8]) -> Option<&'a Object> {
    dict.get(short).or_else(|_| dict.get(long)).ok()
}

fn inline_end(
    data: &[u8],
    start: usize,
    dict: &Dictionary,
    opts: &EditOptions,
    meter: &mut BudgetMeter,
) -> Result<(usize, usize), Failure> {
    let filter = dict_value(dict, b"F", b"Filter");
    let filter = match filter {
        Some(Object::Array(items)) if items.len() == 1 => items.first(),
        other => other,
    };
    let size = match filter {
        None => {
            let integer = |s, l| {
                dict_value(dict, s, l)
                    .and_then(|o| o.as_i64().ok())
                    .and_then(|n| usize::try_from(n).ok())
                    .filter(|n| *n > 0)
                    .ok_or(Failure::Content)
            };
            let w = integer(b"W", b"Width")?;
            let h = integer(b"H", b"Height")?;
            let mask = matches!(
                dict_value(dict, b"IM", b"ImageMask"),
                Some(Object::Boolean(true))
            );
            let bits = if mask {
                1
            } else {
                integer(b"BPC", b"BitsPerComponent")?
            };
            if ![1, 2, 4, 8, 16].contains(&bits) {
                return Err(Failure::Content);
            }
            let components = if mask {
                1
            } else {
                match dict_value(dict, b"CS", b"ColorSpace").and_then(|o| o.as_name().ok()) {
                    Some(b"G" | b"DeviceGray") => 1,
                    Some(b"RGB" | b"DeviceRGB") => 3,
                    Some(b"CMYK" | b"DeviceCMYK") => 4,
                    _ => return Err(Failure::Content),
                }
            };
            w.checked_mul(bits)
                .and_then(|n| n.checked_mul(components))
                .and_then(|n| n.checked_add(7))
                .map(|n| n / 8)
                .and_then(|n| n.checked_mul(h))
                .ok_or(Failure::Content)?
        }
        Some(Object::Name(name)) if matches!(name.as_slice(), b"Fl" | b"FlateDecode") => {
            let mut decoder = flate2::Decompress::new(true);
            let mut chunk = [0u8; 8192];
            loop {
                let before = (decoder.total_in(), decoder.total_out());
                let consumed = usize::try_from(before.0).map_err(|_| Failure::Content)?;
                let status = decoder
                    .decompress(
                        data.get(start + consumed..).ok_or(Failure::Content)?,
                        &mut chunk,
                        flate2::FlushDecompress::None,
                    )
                    .map_err(|_| Failure::Content)?;
                meter.charge_bytes((decoder.total_out() - before.1) as usize)?;
                if decoder.total_out() > opts.max_decompressed_bytes as u64 {
                    return Err(Failure::Content);
                }
                if status == flate2::Status::StreamEnd {
                    break;
                }
                if before == (decoder.total_in(), decoder.total_out()) {
                    return Err(Failure::Content);
                }
            }
            usize::try_from(decoder.total_in()).map_err(|_| Failure::Content)?
        }
        Some(Object::Name(name)) if matches!(name.as_slice(), b"AHx" | b"ASCIIHexDecode") => {
            data[start..]
                .iter()
                .position(|b| *b == b'>')
                .ok_or(Failure::Content)?
                + 1
        }
        Some(Object::Name(name)) if matches!(name.as_slice(), b"A85" | b"ASCII85Decode") => {
            data[start..]
                .windows(2)
                .position(|b| b == b"~>")
                .ok_or(Failure::Content)?
                + 2
        }
        Some(Object::Name(name)) if matches!(name.as_slice(), b"DCT" | b"DCTDecode") => {
            jpeg_size(&data[start..])?
        }
        _ => return Err(Failure::Content),
    };
    let end = start.checked_add(size).ok_or(Failure::Content)?;
    if !data.get(end).is_some_and(|b| ws(*b)) {
        return Err(Failure::Content);
    }
    let ei = skip(data, end);
    if data.get(ei..ei + 2) != Some(b"EI")
        || data.get(ei + 2).is_some_and(|b| !ws(*b) && !delim(*b))
    {
        return Err(Failure::Content);
    }
    Ok((end, ei + 2))
}

pub(crate) fn parse(
    data: &[u8],
    opts: &EditOptions,
    meter: &mut BudgetMeter,
) -> Result<Parsed, Failure> {
    let mut i = 0;
    let mut operands = Vec::new();
    let mut invocations = Vec::new();
    let mut ctm = Affine::IDENTITY;
    let mut stack = Vec::new();
    let mut clips = Tracker::default();
    let mut count = 0usize;
    loop {
        i = skip(data, i);
        if i == data.len() {
            break;
        }
        let start = i;
        let (end, operand) = token(data, start, 0)?;
        i = end;
        if operand {
            operands.push(start..end);
            continue;
        }
        count += 1;
        if count > opts.max_content_operations {
            return Err(Failure::Content);
        }
        let op = &data[start..end];
        if op == b"BI" {
            if !operands.is_empty() {
                return Err(Failure::Content);
            }
            let header = i;
            loop {
                i = skip(data, i);
                let (end, operand) = token(data, i, 0)?;
                if !operand && &data[i..end] == b"ID" {
                    let mut wrapped = b"<< ".to_vec();
                    wrapped.extend_from_slice(&data[header..i]);
                    wrapped.extend_from_slice(b" >> v");
                    let content = Content::decode(&wrapped).map_err(|_| Failure::Content)?;
                    let dict = content
                        .operations
                        .first()
                        .and_then(|o| o.operands.first())
                        .and_then(|o| o.as_dict().ok())
                        .ok_or(Failure::Content)?;
                    if !data.get(end).is_some_and(|b| ws(*b)) {
                        return Err(Failure::Content);
                    }
                    let separator = if data.get(end..end + 2) == Some(b"\r\n") {
                        2
                    } else {
                        1
                    };
                    let from = end + separator;
                    let (to, after) = inline_end(data, from, dict, opts, meter)?;
                    i = after;
                    invocations.push(Invocation {
                        span: start..i,
                        name: None,
                        ctm,
                        clip: ImageClip::Unclipped,
                        inline: Some((dict.clone(), from..to)),
                    });
                    clips.image();
                    break;
                }
                if !operand {
                    return Err(Failure::Content);
                }
                i = end;
            }
            continue;
        }
        let span_start = operands.first().map_or(start, |r: &Range<usize>| r.start);
        // lopdf valida los operandos compuestos. La tokenización anterior
        // garantiza que no acepte silenciosamente un sufijo sin parsear.
        let content = Content::decode(&data[span_start..end]).map_err(|_| Failure::Content)?;
        let operation = content
            .operations
            .first()
            .filter(|_| content.operations.len() == 1)
            .ok_or(Failure::Content)?;
        if operation.operator.as_bytes() != op || operation.operands.len() != operands.len() {
            return Err(Failure::Content);
        }
        match op {
            b"q" | b"Q" => {
                if !operands.is_empty() {
                    return Err(Failure::Content);
                }
                if op == b"q" {
                    stack.push(ctm);
                    clips.begin(end, ctm);
                } else {
                    ctm = stack.pop().ok_or(Failure::Content)?;
                    clips.end()?;
                }
            }
            b"cm" => {
                if operands.len() != 6 {
                    return Err(Failure::Content);
                }
                let mut values = [0.; 6];
                for (value, range) in values.iter_mut().zip(&operands) {
                    *value = number(&data[range.clone()]).ok_or(Failure::Content)?;
                }
                ctm = Affine(values).mul(ctm);
                if ctm.0.iter().any(|v| !v.is_finite()) {
                    return Err(Failure::Content);
                }
            }
            b"Do" => {
                if operation.operands.len() != 1 {
                    return Err(Failure::Content);
                }
                let name = operation.operands[0]
                    .as_name()
                    .map_err(|_| Failure::Content)?
                    .to_vec();
                invocations.push(Invocation {
                    span: span_start..end,
                    name: Some(name),
                    ctm,
                    clip: ImageClip::Unclipped,
                    inline: None,
                });
                clips.image();
            }
            b"m" | b"l" | b"c" | b"v" | b"y" | b"h" | b"re" => {
                let values = operands
                    .iter()
                    .map(|r| number(&data[r.clone()]).ok_or(Failure::Content))
                    .collect::<Result<Vec<_>, _>>()?;
                clips.path(op, &values)?;
            }
            b"W" | b"W*" => clips.clip(),
            b"n" => clips.end_path(ctm)?,
            b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" => {
                clips.paint();
                clips.end_path(ctm)?;
            }
            b"sh" | b"Tj" | b"TJ" | b"'" | b"\"" => clips.paint(),
            b"ID" | b"EI" => return Err(Failure::Content),
            _ => {}
        }
        operands.clear();
    }
    if !operands.is_empty() || !stack.is_empty() {
        return Err(Failure::Content);
    }
    clips.finish();
    for (index, invocation) in invocations.iter_mut().enumerate() {
        invocation.clip = clips.resolve(index, invocation.ctm.bounds());
    }
    Ok(Parsed { invocations })
}
