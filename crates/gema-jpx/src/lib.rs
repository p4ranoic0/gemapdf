#![no_std]
#![forbid(unsafe_code)]
extern crate alloc;
use alloc::vec::Vec;
mod boxes;
mod error;
mod markers;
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
    let _ = markers::parse_main_header(boxes::codestream(bytes)?, &opts.limits)?;
    Err(JpxError::Unsupported(Feature::SampleReconstruction))
}
#[cfg(test)]
mod tests;
