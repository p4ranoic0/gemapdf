//! JP2 boxes: T.800 Annex I. Unknown ancillary boxes are skipped by length.
use crate::{markers::Reader, Feature, JpxError};
type Result<T> = core::result::Result<T, JpxError>;
fn next_box<'a>(r: &mut Reader<'a>) -> Result<(&'a [u8], &'a [u8])> {
    let length = r.u32()?;
    let kind = r.take(4)?;
    let (length, header) = if length == 1 {
        let high = u64::from(r.u32()?);
        let low = u64::from(r.u32()?);
        (
            usize::try_from((high << 32) | low).map_err(|_| JpxError::Limit("box length"))?,
            16,
        )
    } else if length == 0 {
        (r.data.len() - r.pos + 8, 8)
    } else {
        (length as usize, 8)
    };
    let size = length
        .checked_sub(header)
        .ok_or(JpxError::Malformed("box length"))?;
    Ok((kind, r.take(size)?))
}
fn image_header(data: &[u8]) -> Result<(u32, u32, u16)> {
    let mut r = Reader::new(data);
    let mut dims = None;
    let mut colour = false;
    while r.pos < data.len() {
        let (kind, content) = next_box(&mut r)?;
        match kind {
            b"ihdr" => {
                if dims.is_some() {
                    return Err(JpxError::Malformed("duplicate ihdr"));
                }
                let mut h = Reader::new(content);
                let height = h.u32()?;
                let width = h.u32()?;
                let cs = h.u16()?;
                if width == 0 || height == 0 {
                    return Err(JpxError::Malformed("ihdr dimensions"));
                }
                if h.u8()? != 7 {
                    return Err(JpxError::Unsupported(Feature::BitDepth));
                }
                if h.u8()? != 7 {
                    return Err(JpxError::Malformed("ihdr compression"));
                }
                // UnkC is advisory: the mandatory colr box still specifies
                // how to interpret the samples (T.800 I.5.3.1).
                if h.u8()? > 1 {
                    return Err(JpxError::Malformed("ihdr unknown colour flag"));
                }
                if h.u8()? > 1 {
                    return Err(JpxError::Malformed("ihdr IPR"));
                }
                h.done()?;
                dims = Some((width, height, cs));
            }
            b"colr" => {
                if colour {
                    return Err(JpxError::Unsupported(Feature::Colour));
                }
                let mut c = Reader::new(content);
                // Enumerated colour only. PREC orders alternatives in JPX
                // (T.801 M.11.7); with a single colr box it cannot change
                // the choice. APPROX is advisory as well (T.800 I.5.3.3).
                if c.u8()? != 1 {
                    return Err(JpxError::Unsupported(Feature::Colour));
                }
                c.u8()?;
                c.u8()?;
                let space = c.u32()?;
                c.done()?;
                if space != 12 && space != 16 && space != 17 {
                    return Err(JpxError::Unsupported(Feature::Colour));
                }
                colour = true;
            }
            b"pclr" | b"cmap" | b"cdef" => {
                return Err(JpxError::Unsupported(Feature::ChannelMapping))
            }
            b"bpcc" => return Err(JpxError::Unsupported(Feature::BitDepth)),
            _ => {}
        }
    }
    if !colour {
        return Err(JpxError::Malformed("missing colr"));
    }
    dims.ok_or(JpxError::Malformed("missing ihdr"))
}
pub(crate) fn codestream(bytes: &[u8]) -> Result<&[u8]> {
    if bytes.starts_with(&[0xff, 0x4f]) {
        return Ok(bytes);
    }
    let mut r = Reader::new(bytes);
    let (kind, data) = next_box(&mut r)?;
    if kind != b"jP  " || data != [13, 10, 135, 10] {
        return Err(JpxError::Malformed("JP2 signature"));
    }
    let mut ftyp = false;
    let mut dims = None;
    let mut stream = None;
    while r.pos < bytes.len() {
        let (kind, data) = next_box(&mut r)?;
        match kind {
            b"ftyp" => {
                if ftyp || dims.is_some() || data.len() < 12 || data.len() % 4 != 0 {
                    return Err(JpxError::Malformed("ftyp"));
                }
                if !data
                    .get(8..)
                    .ok_or(JpxError::Truncated)?
                    .chunks_exact(4)
                    .any(|b| b == b"jp2 ")
                {
                    return Err(JpxError::Unsupported(Feature::FileType));
                }
                ftyp = true;
            }
            b"jp2h" => {
                if !ftyp || dims.is_some() || stream.is_some() {
                    return Err(JpxError::Malformed("jp2h order"));
                }
                dims = Some(image_header(data)?);
            }
            b"jp2c" => {
                if dims.is_none() || stream.is_some() {
                    return Err(JpxError::Malformed("jp2c order"));
                }
                stream = Some(data);
            }
            _ => {}
        }
    }
    let stream = stream.ok_or(JpxError::Malformed("missing jp2c"))?;
    // Compare the mandatory JP2 metadata with SIZ without allocating or imposing decode limits.
    let mut s = Reader::new(stream);
    if s.u16()? != 0xff4f || s.u16()? != 0xff51 {
        return Err(JpxError::Malformed("SOC/SIZ"));
    }
    s.u16()?;
    s.u16()?;
    let xs = s.u32()?;
    let ys = s.u32()?;
    let xo = s.u32()?;
    let yo = s.u32()?;
    s.take(16)?;
    let cs = s.u16()?;
    if dims
        != Some((
            xs.checked_sub(xo).ok_or(JpxError::Malformed("SIZ width"))?,
            ys.checked_sub(yo)
                .ok_or(JpxError::Malformed("SIZ height"))?,
            cs,
        ))
    {
        return Err(JpxError::Malformed("ihdr/SIZ mismatch"));
    }
    Ok(stream)
}
