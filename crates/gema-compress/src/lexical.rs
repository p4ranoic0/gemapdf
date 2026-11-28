//! Normalización léxica SIN PÉRDIDA de números en content streams.
//!
//! Reescribe la ESCRITURA de los operandos reales sin cambiar su valor
//! decimal: `-68.000000` → `-68`, `0.5` → `.5`, `-0.25` → `-.25`, `5.` → `5`,
//! `+3` → `3`, `007` → `7`, `0.0`/`-0` → `0`. No redondea nada.
//!
//! Todo lo demás pasa byte a byte: cadenas `( )` (con escapes y paréntesis
//! anidados), hex `< >`, diccionarios `<< >>` (también dentro de `BDC`/`DP`),
//! nombres, comentarios, el binario de las imágenes inline (`BI … ID … EI`) y
//! todos los separadores (nunca se funden tokens). Ante cualquier duda
//! (cadena/hex/dict sin cerrar, `>` suelto, imagen inline ambigua) devuelve
//! `None` y el stream queda intacto.

#[inline]
fn is_ws(b: u8) -> bool {
    matches!(b, 0 | 9 | 10 | 12 | 13 | 32)
}

#[inline]
fn is_delim(b: u8) -> bool {
    matches!(
        b,
        b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
    )
}

/// Si `tok` es un número PDF válido (`[+-]? dígitos* [. dígitos*]?`, al menos
/// un dígito) cuya escritura mínima difiere de la original, la agrega a `out`
/// y devuelve `true`. En cualquier otro caso (no es número, p. ej. `1e5`,
/// `--5`, `.`, `1.2.3`; o ya es mínimo) no escribe nada y devuelve `false`.
fn normalize_number(tok: &[u8], out: &mut Vec<u8>) -> bool {
    let (neg, rest) = match tok.first() {
        Some(b'-') => (true, &tok[1..]),
        Some(b'+') => (false, &tok[1..]),
        _ => (false, tok),
    };
    let (int, frac) = match rest.iter().position(|&b| b == b'.') {
        Some(p) => (&rest[..p], &rest[p + 1..]),
        None => (rest, &rest[rest.len()..]),
    };
    if int.is_empty() && frac.is_empty() {
        return false;
    }
    if !int.iter().all(u8::is_ascii_digit) || !frac.iter().all(u8::is_ascii_digit) {
        return false;
    }
    let int = &int[int.iter().take_while(|&&b| b == b'0').count()..];
    let frac = &frac[..frac.iter().rposition(|&b| b != b'0').map_or(0, |p| p + 1)];
    let mark = out.len();
    if int.is_empty() && frac.is_empty() {
        out.push(b'0');
    } else {
        if neg {
            out.push(b'-');
        }
        out.extend_from_slice(int);
        if !frac.is_empty() {
            out.push(b'.');
            out.extend_from_slice(frac);
        }
    }
    if out[mark..] == *tok {
        out.truncate(mark);
        return false;
    }
    true
}

/// Busca el `EI` de una imagen inline desde `from` (índice del espacio que
/// sigue a `ID`). Candidato válido: precedido de espacio, seguido de
/// espacio/EOF y con los siguientes ≤ 16 bytes imprimibles. Devuelve la
/// posición de `EI`. Si el primer candidato no es válido hay ambigüedad (el
/// `EI` podría estar dentro del binario) → `None`.
fn find_inline_end(data: &[u8], from: usize) -> Option<usize> {
    let mut i = from;
    while i + 1 < data.len() {
        if data[i] == b'E'
            && data[i + 1] == b'I'
            && i > 0
            && is_ws(data[i - 1])
            && data.get(i + 2).is_none_or(|&b| is_ws(b))
        {
            let tail = &data[(i + 2).min(data.len())..(i + 18).min(data.len())];
            let clean = tail.iter().all(|&b| is_ws(b) || (0x20..=0x7e).contains(&b));
            return clean.then_some(i);
        }
        i += 1;
    }
    None
}

/// Normaliza los números de un content stream. `None` si la tokenización no
/// es completa e inequívoca o si no hay nada que cambiar.
pub(crate) fn normalize_content(data: &[u8]) -> Option<Vec<u8>> {
    let n = data.len();
    let mut out = Vec::with_capacity(n);
    let mut i = 0;
    let mut depth = 0usize; // anidamiento de << >>
    let mut in_inline_header = false;
    let mut changed = false;
    while i < n {
        let b = data[i];
        if is_ws(b) {
            out.push(b);
            i += 1;
            continue;
        }
        match b {
            b'%' => {
                let end = data[i..]
                    .iter()
                    .position(|&c| c == b'\n' || c == b'\r')
                    .map_or(n, |p| i + p);
                out.extend_from_slice(&data[i..end]);
                i = end;
            }
            b'(' => {
                let start = i;
                let mut nest = 0usize;
                loop {
                    let c = *data.get(i)?;
                    i += 1;
                    match c {
                        b'\\' => {
                            data.get(i)?;
                            i += 1;
                        }
                        b'(' => nest += 1,
                        b')' => {
                            nest -= 1;
                            if nest == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                out.extend_from_slice(&data[start..i]);
            }
            b'<' if data.get(i + 1) == Some(&b'<') => {
                depth += 1;
                out.extend_from_slice(b"<<");
                i += 2;
            }
            b'<' => {
                let end = i + data[i..].iter().position(|&c| c == b'>')? + 1;
                out.extend_from_slice(&data[i..end]);
                i = end;
            }
            b'>' if data.get(i + 1) == Some(&b'>') => {
                depth = depth.checked_sub(1)?;
                out.extend_from_slice(b">>");
                i += 2;
            }
            b'>' | b')' => return None,
            b'[' | b']' | b'{' | b'}' => {
                out.push(b);
                i += 1;
            }
            b'/' => {
                let end = data[i + 1..]
                    .iter()
                    .position(|&c| is_ws(c) || is_delim(c))
                    .map_or(n, |p| i + 1 + p);
                out.extend_from_slice(&data[i..end]);
                i = end;
            }
            _ => {
                let end = data[i..]
                    .iter()
                    .position(|&c| is_ws(c) || is_delim(c))
                    .map_or(n, |p| i + p);
                let tok = &data[i..end];
                i = end;
                if depth > 0 || in_inline_header {
                    out.extend_from_slice(tok);
                    if depth == 0 && tok == b"ID" {
                        // Un único espacio tras ID; el binario va verbatim.
                        in_inline_header = false;
                        let ei = find_inline_end(data, i)?;
                        out.extend_from_slice(&data[i..ei]);
                        i = ei;
                    }
                } else if tok == b"BI" {
                    in_inline_header = true;
                    out.extend_from_slice(tok);
                } else if normalize_number(tok, &mut out) {
                    changed = true;
                } else {
                    out.extend_from_slice(tok);
                }
            }
        }
    }
    if depth != 0 || in_inline_header || !changed {
        return None;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn norm(s: &str) -> String {
        match normalize_content(s.as_bytes()) {
            Some(v) => String::from_utf8(v).unwrap(),
            None => s.to_string(),
        }
    }

    #[test]
    fn trims_trailing_zeros_and_leading_zero() {
        assert_eq!(norm("-68.000000 0.5 m"), "-68 .5 m");
        assert_eq!(norm("-0.25 1.50 l"), "-.25 1.5 l");
        assert_eq!(norm("0.0 -0 0.000 +3 5. 007 00.100"), "0 0 0 3 5 7 .1");
        assert_eq!(norm("1 .5 re"), "1 .5 re");
    }

    #[test]
    fn never_fuses_tokens() {
        let out = norm("1.0 0.50 2.0\n3.0\t4.0");
        assert_eq!(out, "1 .5 2\n3\t4");
        assert_eq!(norm("0.5 0.5"), ".5 .5");
        assert_eq!(norm("[0.5 -0.5]TJ"), "[.5 -.5]TJ");
    }

    #[test]
    fn invalid_numbers_stay() {
        for s in [
            "1e5", "--5", ".", "+", "-", "1.2.3", "0x10", "1.0f", "5-3", "+-1",
        ] {
            assert!(normalize_content(s.as_bytes()).is_none(), "{s}");
        }
        assert_eq!(norm("1e5 2.0"), "1e5 2");
    }

    #[test]
    fn strings_and_hex_verbatim() {
        let s = r"(a 1.0 \( 0.5 \) (nested 2.0) \\) Tj <0A 1.0> Tj 3.0 Td";
        assert_eq!(
            norm(s),
            r"(a 1.0 \( 0.5 \) (nested 2.0) \\) Tj <0A 1.0> Tj 3 Td"
        );
        // paréntesis escapado de cierre al final de la cadena
        assert_eq!(norm(r"(\)) 1.0 w"), r"(\)) 1 w");
    }

    #[test]
    fn dicts_names_comments_verbatim() {
        let s = "/OC << /MCID 1.0 /K [0.50 1.0] /S (x 2.0) >> BDC 1.0 0.50 m % c 1.0\n2.0 l";
        assert_eq!(
            norm(s),
            "/OC << /MCID 1.0 /K [0.50 1.0] /S (x 2.0) >> BDC 1 .5 m % c 1.0\n2 l"
        );
        assert_eq!(norm("/N.0.50 1.0 Do"), "/N.0.50 1 Do");
    }

    #[test]
    fn inline_image_binary_untouched() {
        let mut s = b"1.0 0.5 m BI /W 2.0 /H 1 /BPC 8 /CS /G ID ".to_vec();
        s.extend_from_slice(b"1.0 0.50 \x00\xff(\n");
        s.extend_from_slice(b"\nEI 2.0 w");
        let out = normalize_content(&s).unwrap();
        let expect = {
            let mut e = b"1 .5 m BI /W 2.0 /H 1 /BPC 8 /CS /G ID ".to_vec();
            e.extend_from_slice(b"1.0 0.50 \x00\xff(\n");
            e.extend_from_slice(b"\nEI 2 w");
            e
        };
        assert_eq!(out, expect);
    }

    #[test]
    fn ambiguous_inline_image_leaves_stream_intact() {
        // " EI " dentro del binario, seguido de bytes no imprimibles.
        let mut s = b"1.0 w BI /W 1 /H 1 ID \x01 EI \xff\xfe\xfd\x00\x01 more \nEI Q".to_vec();
        assert!(normalize_content(&s).is_none());
        // sin EI
        s = b"1.0 w BI /W 1 /H 1 ID abc".to_vec();
        assert!(normalize_content(&s).is_none());
    }

    #[test]
    fn incomplete_tokenization_is_left_alone() {
        for s in [
            "1.0 (abc",
            "1.0 <ab",
            "1.0 << /A 1",
            "1.0 >>",
            "1.0 )",
            "1.0 >",
        ] {
            assert!(normalize_content(s.as_bytes()).is_none(), "{s}");
        }
        // BI sin ID
        assert!(normalize_content(b"1.0 BI /W 1").is_none());
    }

    #[test]
    fn idempotent_and_nothing_to_do() {
        let once = norm("-68.000000 0.5 m 1.0 0.0 l");
        assert_eq!(norm(&once), once);
        assert!(normalize_content(b"1 .5 m /F1 12 Tf").is_none());
    }

    /// Valor decimal exacto de un token numérico (signo, dígitos, escala).
    fn value(tok: &str) -> (bool, String, usize) {
        let (neg, r) = match tok.strip_prefix('-') {
            Some(r) => (true, r),
            None => (false, tok.strip_prefix('+').unwrap_or(tok)),
        };
        let (i, f) = r.split_once('.').unwrap_or((r, ""));
        let f = f.trim_end_matches('0');
        let digits = format!("{i}{f}").trim_start_matches('0').to_string();
        let neg = neg && !digits.is_empty();
        let scale = if digits.is_empty() { 0 } else { f.len() };
        (neg, digits, scale)
    }

    #[test]
    fn values_are_preserved_exactly() {
        let toks = [
            "-68.000000",
            "0.5",
            "-0.25",
            "5.",
            "+3",
            "007.100",
            "0.0",
            "-0",
            "123456789012345678901234567890.1000",
            "-.0010",
            ".5000",
            "100",
            "0.00000001",
        ];
        for t in toks {
            let out = norm(&format!("{t} x"));
            let new = out.strip_suffix(" x").unwrap();
            assert_eq!(value(t), value(new), "{t} -> {new}");
            assert!(new.len() <= t.len(), "{t} -> {new}");
            assert_eq!(norm(new), new, "no idempotente: {new}");
        }
    }
}
