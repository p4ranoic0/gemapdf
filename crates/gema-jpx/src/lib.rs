#![no_std]
#![forbid(unsafe_code)]
extern crate alloc;
use alloc::vec::Vec;
mod boxes;
mod error;
mod geometry;
mod markers;
mod tagtree;
mod tier2;
pub use error::{Feature, JpxError};
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub max_pixels: u64,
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
#[derive(Clone, Copy, Debug, Default)]
pub struct DecodeOptions {
    pub discard_levels: u8,
    pub limits: Limits,
}
#[derive(Debug)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub components: u8,
    pub samples: Vec<u8>,
}
pub fn decode(bytes: &[u8], opts: &DecodeOptions) -> Result<Image, JpxError> {
    let raw = boxes::codestream(bytes)?;
    let header = markers::parse_main_header(raw, &opts.limits)?;
    let mut bands = Vec::new();
    for component in 0..header.siz.components {
        let component_bands = geometry::code_blocks(&header, component, opts.discard_levels)?;
        bands
            .try_reserve(component_bands.len())
            .map_err(|_| JpxError::Limit("band allocation"))?;
        bands.extend(component_bands);
    }
    let body = raw
        .get(header.tile_body.clone())
        .ok_or(JpxError::Truncated)?;
    tier2::read_packets(body, &header, &mut bands)?;
    Err(JpxError::Unsupported(Feature::SampleReconstruction))
}
#[cfg(test)]
mod tests;
