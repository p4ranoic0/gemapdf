#![doc = include_str!("../README.md")]
#![no_std]
#![warn(missing_docs)]
#![forbid(unsafe_code)]
extern crate alloc;
use alloc::vec::Vec;
mod boxes;
mod dwt;
mod error;
mod geometry;
mod markers;
mod mq;
mod tagtree;
mod tier1;
mod tier2;
pub use error::{Feature, JpxError};
/// Bounds checked before large allocations.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Maximum pixels in the complete image, not per tile. Default 100 000 000.
    pub max_pixels: u64,
    /// Maximum number of components. Default 4.
    pub max_components: u8,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            max_pixels: 100_000_000,
            max_components: 4,
        }
    }
}
/// How to decode.
#[derive(Clone, Copy, Debug, Default)]
pub struct DecodeOptions {
    /// Finest wavelet levels to skip. Each output bound is `ceil(bound / 2^n)`;
    /// at origin zero this gives `ceil(w / 2^n)` × `ceil(h / 2^n)`.
    /// More levels than the codestream has is [`Feature::DiscardLevels`].
    pub discard_levels: u8,
    /// Bounds on the output and the header.
    pub limits: Limits,
}
/// A decoded image.
#[derive(Debug)]
pub struct Image {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// 1 (gray), 3 (RGB), or more raw channels (e.g. 4 for CMYK in a PDF).
    pub components: u8,
    /// `width × height × components` samples, row-major and interleaved.
    pub samples: Vec<u8>,
}
// shortcut: presupuesto fijo de muestras × pasadas, no en `Limits` para no romper
// la API pública; mover a `Limits` en el próximo minor. La parte fija cubre
// 100 Mpx a 42 pasadas; el resto escala con los bytes que de verdad llegaron.
const MAX_PASS_SAMPLES: u64 = 1 << 32;
const PASS_SAMPLES_PER_BYTE: u64 = 2048;

/// Decodes a JP2 file or a raw codestream (starting with `FF4F`) to 8-bit samples.
pub fn decode(bytes: &[u8], opts: &DecodeOptions) -> Result<Image, JpxError> {
    let raw = boxes::codestream(bytes)?;
    let header = markers::parse_main_header(raw, &opts.limits)?;
    if header
        .component_cod
        .iter()
        .any(|c| opts.discard_levels > c.levels)
    {
        return Err(JpxError::Unsupported(Feature::DiscardLevels));
    }
    let output = header.siz.bounds().reduced(opts.discard_levels);
    let (width, height) = (output.width() as u32, output.height() as u32);
    let pixels = u64::from(width) * u64::from(height);
    if pixels > opts.limits.max_pixels {
        return Err(JpxError::Limit("pixels"));
    }
    let components = header.siz.components;
    let len = usize::try_from(pixels)
        .ok()
        .and_then(|n| n.checked_mul(usize::from(components)))
        .ok_or(JpxError::Limit("output allocation"))?;
    let mut samples = Vec::new();
    samples
        .try_reserve_exact(len)
        .map_err(|_| JpxError::Limit("output allocation"))?;
    samples.resize(len, 0);
    let mut budget =
        MAX_PASS_SAMPLES.saturating_add(PASS_SAMPLES_PER_BYTE.saturating_mul(raw.len() as u64));
    // Only one tile's bands, concatenated packets and component planes are live
    // at a time. The output and pixel limit always cover the entire image.
    for tile in &header.tiles {
        let mut bands = Vec::new();
        for component in 0..components {
            let component_bands =
                geometry::code_blocks(&header, tile.bounds, component, opts.discard_levels)?;
            bands
                .try_reserve(component_bands.len())
                .map_err(|_| JpxError::Limit("band allocation"))?;
            bands.extend(component_bands);
        }
        let body = tile.data(raw)?;
        tier2::read_packets(&body, &header, &mut bands)?;
        for block in bands.iter().filter(|b| b.retained).flat_map(|b| &b.blocks) {
            let area = u64::from(block.x1 - block.x0) * u64::from(block.y1 - block.y0);
            budget = budget
                .checked_sub(area * u64::from(block.passes))
                .ok_or(JpxError::Limit("coding passes"))?;
        }
        let reduced = tile.bounds.reduced(opts.discard_levels);
        let planes = decode_tile(&header, tile.bounds, &bands, opts.discard_levels)?;
        let channels = usize::from(components);
        for y in 0..reduced.height() {
            let dst_y = (reduced.y0 - output.y0) as usize + y;
            for x in 0..reduced.width() {
                let dst_x = (reduced.x0 - output.x0) as usize + x;
                let dst = (dst_y * output.width() + dst_x) * channels;
                for (c, plane) in planes.iter().enumerate() {
                    let v = plane[y * reduced.width() + x] + 128.0;
                    let rounded = if v >= 0.0 { v + 0.5 } else { v - 0.5 } as i32;
                    samples[dst + c] = rounded.clamp(0, 255) as u8;
                }
            }
        }
    }
    Ok(Image {
        width,
        height,
        components,
        samples,
    })
}

fn decode_tile(
    header: &markers::Header,
    tile: markers::Bounds,
    bands: &[geometry::Band],
    discard: u8,
) -> Result<Vec<Vec<f32>>, JpxError> {
    let reduced = tile.reduced(discard);
    let (width, height) = (reduced.width() as u32, reduced.height() as u32);
    let d = u32::from(discard);
    let (w, h) = (width as usize, height as usize);
    let mut planes: Vec<Vec<f32>> = Vec::new();
    let mut tmp = Vec::new();
    let mut values = Vec::new();
    for component in 0..header.siz.components {
        let cod = header
            .component_cod
            .get(usize::from(component))
            .ok_or(JpxError::Malformed("component style"))?;
        let quant = header
            .component_qcd
            .get(usize::from(component))
            .ok_or(JpxError::Malformed("component quantization"))?;
        let levels = u32::from(cod.levels);
        let target = levels - d;
        // Size of resolution r of this component.
        let size = |r: u32| {
            let s = levels - r;
            (
                tile.reduced(s as u8).width(),
                tile.reduced(s as u8).height(),
            )
        };
        let mut plane = Vec::new();
        plane
            .try_reserve_exact(w * h)
            .map_err(|_| JpxError::Limit("component plane"))?;
        plane.resize(w * h, 0f32);
        for band in bands
            .iter()
            .filter(|b| b.component == component && b.retained)
        {
            let r = u32::from(band.resolution);
            let (ox, oy, gain, index) = if r == 0 {
                (0, 0, 0, 0)
            } else {
                let (lw, lh) = size(r - 1);
                let base = 1 + 3 * (r as usize - 1);
                match band.kind {
                    geometry::BandKind::Hl => (lw, 0, 1, base),
                    geometry::BandKind::Lh => (0, lh, 1, base + 1),
                    geometry::BandKind::Hh => (lw, lh, 2, base + 2),
                    geometry::BandKind::Ll => {
                        return Err(JpxError::Malformed("LL above resolution 0"))
                    }
                }
            };
            let step = *quant
                .steps
                .get(index)
                .ok_or(JpxError::Malformed("quantization step"))?;
            let exponent = i32::from(step >> 11);
            let mantissa = f32::from(step & 0x7ff);
            let planes_b = i32::from(quant.guard_bits) + exponent - 1;
            // Δb = 2^(Rb − εb)·(1 + μb/2^11), Rb = 8 + gain (E.1.1.1); halved for the fractional bit.
            let delta = pow2(8 + gain - exponent) * (1.0 + mantissa / 2048.0) * 0.5;
            for block in &band.blocks {
                let bw = (block.x1 - block.x0) as usize;
                let bh = (block.y1 - block.y0) as usize;
                let planes = planes_b - i32::from(block.zero_bitplanes);
                if block.passes > 0 && planes <= 0 {
                    return Err(JpxError::Malformed("zero bit-planes"));
                }
                values.clear();
                values.resize(bw * bh, 0i32);
                tier1::decode_block(
                    &block.data,
                    bw,
                    bh,
                    band.kind,
                    u8::try_from(planes.max(0)).map_err(|_| JpxError::Malformed("bit-planes"))?,
                    block.passes,
                    &mut values,
                )?;
                for y in 0..bh {
                    let row = (oy + (block.y0 - band.y0) as usize + y) * w
                        + ox
                        + (block.x0 - band.x0) as usize;
                    let dst = plane
                        .get_mut(row..row + bw)
                        .ok_or(JpxError::Malformed("code-block outside band"))?;
                    for (out, v) in dst.iter_mut().zip(&values[y * bw..(y + 1) * bw]) {
                        *out = if cod.wavelet == 1 {
                            (v / 2) as f32
                        } else {
                            *v as f32 * delta
                        };
                    }
                }
            }
        }
        for r in 1..=target {
            let bounds = tile.reduced((levels - r) as u8);
            dwt::synthesize_level(&mut plane, w, bounds, cod.wavelet, &mut tmp);
        }
        planes.push(plane);
    }
    if header.cod.mct == 1 {
        if let [y, cb, cr, ..] = planes.as_mut_slice() {
            if header.cod.wavelet == 1 {
                dwt::inverse_rct(y, cb, cr);
            } else {
                dwt::inverse_ict(y, cb, cr);
            }
        } else {
            return Err(JpxError::Unsupported(Feature::Mct));
        }
    }
    Ok(planes)
}

/// 2^e as f32 for the exponents a quantization step can produce.
fn pow2(e: i32) -> f32 {
    let e = e.clamp(-126, 127);
    f32::from_bits(((e + 127) as u32) << 23)
}
#[cfg(test)]
mod tests;
