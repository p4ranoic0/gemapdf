//! Codestream syntax: T.800 (08/2002), Annex A.
use crate::{Feature, JpxError, Limits};
use alloc::vec::Vec;
use core::ops::Range;
type Result<T> = core::result::Result<T, JpxError>;

pub(crate) struct Reader<'a> {
    pub data: &'a [u8],
    pub pos: usize,
}
impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }
    pub fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self.pos.checked_add(n).ok_or(JpxError::Truncated)?;
        let out = self.data.get(self.pos..end).ok_or(JpxError::Truncated)?;
        self.pos = end;
        Ok(out)
    }
    pub fn u8(&mut self) -> Result<u8> {
        self.take(1)?.first().copied().ok_or(JpxError::Truncated)
    }
    pub fn u16(&mut self) -> Result<u16> {
        let b: [u8; 2] = self.take(2)?.try_into().map_err(|_| JpxError::Truncated)?;
        Ok(u16::from_be_bytes(b))
    }
    pub fn u32(&mut self) -> Result<u32> {
        let b: [u8; 4] = self.take(4)?.try_into().map_err(|_| JpxError::Truncated)?;
        Ok(u32::from_be_bytes(b))
    }
    pub fn done(&self) -> Result<()> {
        if self.pos != self.data.len() {
            Err(JpxError::Malformed("segment length"))
        } else {
            Ok(())
        }
    }
}
#[derive(Clone, Debug)]
#[allow(dead_code)] // Dimensions are consumed by Task 2.
pub(crate) struct Siz {
    pub width: u32,
    pub height: u32,
    pub components: u8,
}
#[derive(Clone, Debug)]
#[allow(dead_code)] // Block geometry and wavelet are consumed by Tasks 2–4.
pub(crate) struct Cod {
    pub levels: u8,
    pub block_width: u32,
    pub block_height: u32,
    pub wavelet: u8,
    pub mct: u8,
}
#[derive(Clone, Debug)]
#[allow(dead_code)] // Quantization coefficients are consumed by Task 4.
pub(crate) struct Quantization {
    pub guard_bits: u8,
    pub steps: Vec<u16>,
}
#[derive(Debug)]
#[allow(dead_code)] // Component overrides and tile range are consumed by Tasks 2–4.
pub(crate) struct Header {
    pub siz: Siz,
    pub cod: Cod,
    pub qcd: u8,
    pub quantization: Quantization,
    pub component_cod: Vec<Cod>,
    pub component_qcd: Vec<Quantization>,
    pub tile_body: Range<usize>,
}
fn unsupported<T>(f: Feature) -> Result<T> {
    Err(JpxError::Unsupported(f))
}
fn parse_siz(data: &[u8], limits: &Limits) -> Result<Siz> {
    let mut r = Reader::new(data);
    if r.u16()? != 0 {
        return unsupported(Feature::Capabilities);
    }
    let xs = r.u32()?;
    let ys = r.u32()?;
    let xo = r.u32()?;
    let yo = r.u32()?;
    let xt = r.u32()?;
    let yt = r.u32()?;
    let xto = r.u32()?;
    let yto = r.u32()?;
    let cs = r.u16()?;
    let width = xs
        .checked_sub(xo)
        .filter(|&v| v > 0)
        .ok_or(JpxError::Malformed("image width"))?;
    let height = ys
        .checked_sub(yo)
        .filter(|&v| v > 0)
        .ok_or(JpxError::Malformed("image height"))?;
    if u64::from(width) * u64::from(height) > limits.max_pixels {
        return Err(JpxError::Limit("pixels"));
    }
    if cs > u16::from(limits.max_components) {
        return Err(JpxError::Limit("components"));
    }
    if cs != 1 && cs != 3 {
        return unsupported(Feature::Components);
    }
    if xt == 0 || yt == 0 {
        return Err(JpxError::Malformed("tile dimensions"));
    }
    if xto > xo
        || yto > yo
        || u64::from(xto) + u64::from(xt) <= u64::from(xo)
        || u64::from(yto) + u64::from(yt) <= u64::from(yo)
    {
        return Err(JpxError::Malformed("tile origin"));
    }
    if u64::from(xto) + u64::from(xt) < u64::from(xs)
        || u64::from(yto) + u64::from(yt) < u64::from(ys)
    {
        return unsupported(Feature::Tiles);
    }
    if xo != 0 || yo != 0 || xto != 0 || yto != 0 {
        return unsupported(Feature::Origin);
    }
    for _ in 0..cs {
        if r.u8()? != 7 {
            return unsupported(Feature::BitDepth);
        }
        let dx = r.u8()?;
        let dy = r.u8()?;
        if dx == 0 || dy == 0 {
            return Err(JpxError::Malformed("component sampling"));
        }
        if dx != 1 || dy != 1 {
            return unsupported(Feature::Subsampling);
        }
    }
    r.done()?;
    Ok(Siz {
        width,
        height,
        components: cs as u8,
    })
}
fn coding_style(r: &mut Reader<'_>, flags: u8, mct: u8) -> Result<Cod> {
    if flags & !7 != 0 {
        return Err(JpxError::Malformed("coding flags"));
    }
    if flags & 6 != 0 {
        return unsupported(Feature::SopEph);
    }
    let levels = r.u8()?;
    if levels > 5 {
        return unsupported(Feature::DecompositionLevels);
    }
    let bw = r.u8()?;
    let bh = r.u8()?;
    if bw != 4 || bh != 4 {
        return unsupported(Feature::CodeBlockSize);
    }
    if r.u8()? != 0 {
        return unsupported(Feature::CodeBlockStyle);
    }
    let wavelet = r.u8()?;
    if wavelet != 0 {
        return unsupported(Feature::Wavelet);
    }
    if flags & 1 != 0 {
        for _ in 0..=levels {
            if r.u8()? != 0xff {
                return unsupported(Feature::Precincts);
            }
        }
    }
    r.done()?;
    Ok(Cod {
        levels,
        block_width: 64,
        block_height: 64,
        wavelet,
        mct,
    })
}
fn parse_cod(data: &[u8], components: u8) -> Result<Cod> {
    let mut r = Reader::new(data);
    let flags = r.u8()?;
    if r.u8()? != 0 {
        return unsupported(Feature::Progression);
    }
    if r.u16()? != 1 {
        return unsupported(Feature::Layers);
    }
    let mct = r.u8()?;
    if mct > 1 || (mct == 1 && components != 3) {
        return unsupported(Feature::Mct);
    }
    coding_style(&mut r, flags, mct)
}
fn parse_qcd(data: &[u8]) -> Result<Quantization> {
    let mut r = Reader::new(data);
    let sq = r.u8()?;
    if sq & 31 != 2 {
        return unsupported(Feature::Quantization);
    }
    let mut steps = Vec::new();
    if data.len() > 1 + 2 * 16 || data.len() % 2 != 1 {
        return Err(JpxError::Malformed("quantization length"));
    }
    steps
        .try_reserve_exact((data.len() - 1) / 2)
        .map_err(|_| JpxError::Limit("quantization allocation"))?;
    while r.pos < data.len() {
        steps.push(r.u16()?);
    }
    Ok(Quantization {
        guard_bits: sq >> 5,
        steps,
    })
}
fn segment<'a>(r: &mut Reader<'a>) -> Result<&'a [u8]> {
    let len = r
        .u16()?
        .checked_sub(2)
        .ok_or(JpxError::Malformed("marker length"))?;
    r.take(usize::from(len))
}
pub(crate) fn parse_main_header(bytes: &[u8], limits: &Limits) -> Result<Header> {
    let mut r = Reader::new(bytes);
    if r.u16()? != 0xff4f || r.u16()? != 0xff51 {
        return Err(JpxError::Malformed("SOC/SIZ"));
    }
    let siz = parse_siz(segment(&mut r)?, limits)?;
    let mut cod = None;
    let mut quantization = None;
    let mut coc = [None, None, None];
    let mut qcc = [None, None, None];
    let sot;
    loop {
        let marker = r.u16()?;
        if marker == 0xff90 {
            sot = r.pos - 2;
            break;
        }
        let data = segment(&mut r)?;
        match marker {
            0xff52 => {
                if cod.is_some() {
                    return Err(JpxError::Malformed("duplicate COD"));
                }
                cod = Some(parse_cod(data, siz.components)?);
            }
            0xff5c => {
                if quantization.is_some() {
                    return Err(JpxError::Malformed("duplicate QCD"));
                }
                quantization = Some(parse_qcd(data)?);
            }
            0xff53 | 0xff5d => {
                let mut c = Reader::new(data);
                let index = usize::from(c.u8()?);
                if index >= usize::from(siz.components) {
                    return Err(JpxError::Malformed("component index"));
                }
                if marker == 0xff53 {
                    let slot = coc.get_mut(index).ok_or(JpxError::Malformed("COC index"))?;
                    if slot.is_some() {
                        return Err(JpxError::Malformed("duplicate COC"));
                    }
                    let flags = c.u8()?;
                    *slot = Some(coding_style(&mut c, flags, 0)?);
                } else {
                    let slot = qcc.get_mut(index).ok_or(JpxError::Malformed("QCC index"))?;
                    if slot.is_some() {
                        return Err(JpxError::Malformed("duplicate QCC"));
                    }
                    *slot = Some(parse_qcd(c.data.get(c.pos..).ok_or(JpxError::Truncated)?)?);
                }
            }
            0xff64 => {
                if data.len() < 2 {
                    return Err(JpxError::Malformed("COM length"));
                }
            }
            0xff5e => return unsupported(Feature::Roi),
            0xff5f => return unsupported(Feature::Progression),
            _ => return unsupported(Feature::Marker(marker)),
        }
    }
    let cod = cod.ok_or(JpxError::Malformed("missing COD"))?;
    let quantization = quantization.ok_or(JpxError::Malformed("missing QCD"))?;
    let mut component_cod = Vec::new();
    let mut component_qcd = Vec::new();
    for c in 0..usize::from(siz.components) {
        let mut style = match coc.get(c).and_then(Clone::clone) {
            Some(style) => style,
            None => cod.clone(),
        };
        style.mct = cod.mct;
        let q = match qcc.get(c).and_then(Clone::clone) {
            Some(q) => q,
            None => quantization.clone(),
        };
        if q.steps.len() != 1 + 3 * usize::from(style.levels) {
            return Err(JpxError::Malformed("QCD/QCC band count"));
        }
        component_cod.push(style);
        component_qcd.push(q);
    }
    let mut t = Reader::new(segment(&mut r)?);
    if t.data.len() != 8 {
        return Err(JpxError::Malformed("SOT length"));
    }
    if t.u16()? != 0 {
        return unsupported(Feature::Tiles);
    }
    let length = usize::try_from(t.u32()?).map_err(|_| JpxError::Limit("tile length"))?;
    if t.u8()? != 0 || t.u8()? > 1 {
        return unsupported(Feature::TileParts);
    }
    // A single tile-part may use Psot=0 (extends to EOC).
    let tile_end = if length == 0 {
        bytes.len().checked_sub(2).ok_or(JpxError::Truncated)?
    } else {
        sot.checked_add(length).ok_or(JpxError::Truncated)?
    };
    if r.u16()? != 0xff93 {
        return unsupported(Feature::TileHeader);
    }
    if tile_end < r.pos {
        return Err(JpxError::Malformed("Psot"));
    }
    let start = r.pos;
    r.take(tile_end - r.pos)?;
    if r.u16()? != 0xffd9 {
        return Err(JpxError::Malformed("EOC"));
    }
    r.done()?;
    Ok(Header {
        siz,
        cod,
        qcd: 2,
        quantization,
        component_cod,
        component_qcd,
        tile_body: start..tile_end,
    })
}
