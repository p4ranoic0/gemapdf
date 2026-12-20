//! Codestream syntax: T.800 (08/2002), Annex A.
use crate::{Feature, JpxError, Limits};
use alloc::borrow::Cow;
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
pub(crate) struct Siz {
    pub width: u32,
    pub height: u32,
    pub components: u8,
    pub x0: u32,
    pub y0: u32,
    pub tile_width: u32,
    pub tile_height: u32,
    pub tile_x0: u32,
    pub tile_y0: u32,
    pub columns: u32,
    pub rows: u32,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Bounds {
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
}
impl Bounds {
    pub fn reduced(self, discard: u8) -> Self {
        let divisor = 1u32 << discard;
        Self {
            x0: self.x0.div_ceil(divisor),
            y0: self.y0.div_ceil(divisor),
            x1: self.x1.div_ceil(divisor),
            y1: self.y1.div_ceil(divisor),
        }
    }
    pub fn width(self) -> usize {
        (self.x1 - self.x0) as usize
    }
    pub fn height(self) -> usize {
        (self.y1 - self.y0) as usize
    }
}
impl Siz {
    pub fn bounds(&self) -> Bounds {
        Bounds {
            x0: self.x0,
            y0: self.y0,
            x1: self.x0 + self.width,
            y1: self.y0 + self.height,
        }
    }
    fn tile_bounds(&self, index: u32) -> Bounds {
        let image = self.bounds();
        let x =
            u64::from(self.tile_x0) + u64::from(index % self.columns) * u64::from(self.tile_width);
        let y =
            u64::from(self.tile_y0) + u64::from(index / self.columns) * u64::from(self.tile_height);
        Bounds {
            x0: (x as u32).max(image.x0),
            y0: (y as u32).max(image.y0),
            x1: (x + u64::from(self.tile_width)).min(u64::from(image.x1)) as u32,
            y1: (y + u64::from(self.tile_height)).min(u64::from(image.y1)) as u32,
        }
    }
}

#[derive(Debug)]
pub(crate) struct Tile {
    pub bounds: Bounds,
    pub parts: Vec<Range<usize>>,
    declared_parts: Option<u8>,
}
impl Tile {
    pub fn data<'a>(&self, raw: &'a [u8]) -> Result<Cow<'a, [u8]>> {
        if let [part] = self.parts.as_slice() {
            return raw
                .get(part.clone())
                .map(Cow::Borrowed)
                .ok_or(JpxError::Truncated);
        }
        let len = self.parts.iter().try_fold(0usize, |n, r| {
            n.checked_add(r.len()).ok_or(JpxError::Limit("tile data"))
        })?;
        let mut data = Vec::new();
        data.try_reserve_exact(len)
            .map_err(|_| JpxError::Limit("tile data allocation"))?;
        for part in &self.parts {
            data.extend_from_slice(raw.get(part.clone()).ok_or(JpxError::Truncated)?);
        }
        Ok(Cow::Owned(data))
    }
}
// Read only by the tests that check the parsed header.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone, Debug)]
pub(crate) struct Cod {
    pub progression: u8,
    pub layers: u16,
    pub levels: u8,
    pub block_width: u32,
    pub block_height: u32,
    pub wavelet: u8,
    pub mct: u8,
}
#[derive(Clone, Debug)]
pub(crate) struct Quantization {
    pub style: u8,
    pub guard_bits: u8,
    pub steps: Vec<u16>,
}
// Read only by the tests that check the parsed header.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug)]
pub(crate) struct Header {
    pub siz: Siz,
    pub cod: Cod,
    pub qcd: u8,
    pub component_cod: Vec<Cod>,
    pub component_qcd: Vec<Quantization>,
    pub tiles: Vec<Tile>,
}
fn unsupported<T>(f: Feature) -> Result<T> {
    Err(JpxError::Unsupported(f))
}
// shortcut: límites fijos y no en `Limits` para no romper la API pública
// (añadir campos a `Limits` exige 0.15); mover a `Limits` en el próximo minor.
const MAX_LAYERS: u16 = 256;
/// Máximo de T.800 para la rejilla de tiles.
const MAX_TILES: u32 = 65_535;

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
    if cs != 1 && cs < 3 {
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
    let columns = (xs - xto).div_ceil(xt);
    let rows = (ys - yto).div_ceil(yt);
    if u64::from(columns) * u64::from(rows) > u64::from(MAX_TILES) {
        return Err(JpxError::Limit("tiles"));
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
        x0: xo,
        y0: yo,
        tile_width: xt,
        tile_height: yt,
        tile_x0: xto,
        tile_y0: yto,
        columns,
        rows,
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
    if !matches!(bw, 3 | 4) || !matches!(bh, 3 | 4) {
        return unsupported(Feature::CodeBlockSize);
    }
    if r.u8()? != 0 {
        return unsupported(Feature::CodeBlockStyle);
    }
    let wavelet = r.u8()?;
    if wavelet > 1 {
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
        progression: 0,
        layers: 1,
        levels,
        block_width: 1 << (bw + 2),
        block_height: 1 << (bh + 2),
        wavelet,
        mct,
    })
}
fn parse_cod(data: &[u8], components: u8) -> Result<Cod> {
    let mut r = Reader::new(data);
    let flags = r.u8()?;
    let progression = r.u8()?;
    if progression > 4 {
        return unsupported(Feature::Progression);
    }
    let layers = r.u16()?;
    if layers == 0 {
        return Err(JpxError::Malformed("zero layers"));
    }
    if layers > MAX_LAYERS {
        return Err(JpxError::Limit("layers"));
    }
    let mct = r.u8()?;
    if mct > 1 || (mct == 1 && components < 3) {
        return unsupported(Feature::Mct);
    }
    let mut cod = coding_style(&mut r, flags, mct)?;
    cod.progression = progression;
    cod.layers = layers;
    Ok(cod)
}
fn parse_qcd(data: &[u8]) -> Result<Quantization> {
    let mut r = Reader::new(data);
    let sq = r.u8()?;
    let style = sq & 31;
    if style != 0 && style != 2 {
        return unsupported(Feature::Quantization);
    }
    let mut steps = Vec::new();
    let step_size = if style == 0 { 1 } else { 2 };
    if data.len() > 1 + step_size * 16 || !(data.len() - 1).is_multiple_of(step_size) {
        return Err(JpxError::Malformed("quantization length"));
    }
    steps
        .try_reserve_exact((data.len() - 1) / step_size)
        .map_err(|_| JpxError::Limit("quantization allocation"))?;
    while r.pos < data.len() {
        steps.push(if style == 0 {
            let byte = r.u8()?;
            if byte & 7 != 0 {
                return Err(JpxError::Malformed("quantization reserved bits"));
            }
            u16::from(byte) << 8
        } else {
            r.u16()?
        });
    }
    Ok(Quantization {
        style,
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
    let mut coc = Vec::new();
    let mut qcc = Vec::new();
    let components = usize::from(siz.components);
    coc.try_reserve_exact(components)
        .map_err(|_| JpxError::Limit("COC allocation"))?;
    qcc.try_reserve_exact(components)
        .map_err(|_| JpxError::Limit("QCC allocation"))?;
    coc.resize_with(components, || None);
    qcc.resize_with(components, || None);
    loop {
        let marker = r.u16()?;
        if marker == 0xff90 {
            r.pos -= 2;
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
        if (style.wavelet == 1 && q.style != 0) || (style.wavelet == 0 && q.style != 2) {
            return unsupported(Feature::Quantization);
        }
        if cod.mct == 1 && c < 3 && style.wavelet != cod.wavelet {
            return unsupported(Feature::Mct);
        }
        component_cod.push(style);
        component_qcd.push(q);
    }
    let mut tiles = Vec::new();
    let tile_count = siz.columns as usize * siz.rows as usize;
    tiles
        .try_reserve_exact(tile_count)
        .map_err(|_| JpxError::Limit("tiles allocation"))?;
    for index in 0..tile_count {
        tiles.push(Tile {
            bounds: siz.tile_bounds(index as u32),
            parts: Vec::new(),
            declared_parts: None,
        });
    }
    loop {
        let sot = r.pos;
        match r.u16()? {
            0xffd9 => break,
            0xff90 => {}
            _ => return Err(JpxError::Malformed("SOT/EOC")),
        }
        let mut t = Reader::new(segment(&mut r)?);
        if t.data.len() != 8 {
            return Err(JpxError::Malformed("SOT length"));
        }
        let tile = tiles
            .get_mut(usize::from(t.u16()?))
            .ok_or(JpxError::Malformed("tile index"))?;
        let length = usize::try_from(t.u32()?).map_err(|_| JpxError::Limit("tile length"))?;
        let part = t.u8()?;
        let count = t.u8()?;
        if usize::from(part) != tile.parts.len() {
            return Err(JpxError::Malformed("tile-part order"));
        }
        if count != 0 {
            if part >= count || tile.declared_parts.is_some_and(|n| n != count) {
                return Err(JpxError::Malformed("tile-part count"));
            }
            tile.declared_parts = Some(count);
        }
        let end = if length == 0 {
            bytes.len().checked_sub(2).ok_or(JpxError::Truncated)?
        } else {
            sot.checked_add(length).ok_or(JpxError::Truncated)?
        };
        if r.u16()? != 0xff93 {
            return unsupported(Feature::TileHeader);
        }
        if end < r.pos {
            return Err(JpxError::Malformed("Psot"));
        }
        let start = r.pos;
        r.take(end - start)?;
        tile.parts
            .try_reserve(1)
            .map_err(|_| JpxError::Limit("tile-parts allocation"))?;
        tile.parts.push(start..end);
    }
    r.done()?;
    for tile in &tiles {
        if tile.parts.is_empty()
            || tile
                .declared_parts
                .is_some_and(|n| usize::from(n) != tile.parts.len())
        {
            return Err(JpxError::Malformed("missing tile-parts"));
        }
    }
    Ok(Header {
        siz,
        cod,
        qcd: quantization.style,
        component_cod,
        component_qcd,
        tiles,
    })
}
