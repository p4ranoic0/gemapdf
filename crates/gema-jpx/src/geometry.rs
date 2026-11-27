//! Zero-origin, unsubsampled geometry, T.800 (08/2002) B.5–B.7.
//! Band offsets follow (B-15); code-block partitions are anchored at (0,0).
use crate::{markers::Header, Feature, JpxError};
use alloc::vec::Vec;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BandKind {
    Ll,
    Hl,
    Lh,
    Hh,
}
#[derive(Debug)]
#[allow(dead_code)] // Coordinates are consumed by tier-1 and IDWT (Tasks 3–4).
pub(crate) struct CodeBlock {
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
    pub zero_bitplanes: u8,
    pub passes: u8,
    pub data: Vec<u8>,
}
#[derive(Debug)]
#[allow(dead_code)] // Band kind and bounds are consumed by Tasks 3–4.
pub(crate) struct Band {
    pub component: u8,
    pub resolution: u8,
    pub kind: BandKind,
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
    pub columns: u32,
    pub rows: u32,
    pub retained: bool,
    pub blocks: Vec<CodeBlock>,
}
/// Keep the geometry of discarded resolutions to parse every packet, without copying its body.
pub(crate) fn code_blocks(
    header: &Header,
    component: u8,
    discard_levels: u8,
) -> Result<Vec<Band>, JpxError> {
    let cod = header
        .component_cod
        .get(usize::from(component))
        .ok_or(JpxError::Malformed("geometry component"))?;
    if cod.levels > 5 {
        return Err(JpxError::Unsupported(Feature::DecompositionLevels));
    }
    if discard_levels > cod.levels {
        return Err(JpxError::Unsupported(Feature::DiscardLevels));
    }
    if cod.block_width != 64 || cod.block_height != 64 {
        return Err(JpxError::Unsupported(Feature::CodeBlockSize));
    }
    if header.siz.width > 32768 || header.siz.height > 32768 {
        return Err(JpxError::Unsupported(Feature::Precincts));
    }
    let mut bands = Vec::new();
    bands
        .try_reserve_exact(1 + 3 * usize::from(cod.levels))
        .map_err(|_| JpxError::Limit("band allocation"))?;
    for resolution in 0..=cod.levels {
        let kinds: &[BandKind] = if resolution == 0 {
            &[BandKind::Ll]
        } else {
            &[BandKind::Hl, BandKind::Lh, BandKind::Hh]
        };
        let n = if resolution == 0 {
            cod.levels
        } else {
            cod.levels - resolution + 1
        };
        for &kind in kinds {
            let high_x = matches!(kind, BandKind::Hl | BandKind::Hh);
            let high_y = matches!(kind, BandKind::Lh | BandKind::Hh);
            // ceil((size - 2^(n-1) * high) / 2^n), including negative numerators.
            let extent = |size: u32, high: bool| {
                if high {
                    size.div_ceil(1 << (n - 1)) / 2
                } else {
                    size.div_ceil(1 << n)
                }
            };
            let width = extent(header.siz.width, high_x);
            let height = extent(header.siz.height, high_y);
            let columns = width.div_ceil(64);
            let rows = height.div_ceil(64);
            let count = usize::try_from(u64::from(columns) * u64::from(rows))
                .map_err(|_| JpxError::Limit("code-block count"))?;
            let mut blocks = Vec::new();
            blocks
                .try_reserve_exact(count)
                .map_err(|_| JpxError::Limit("code-block allocation"))?;
            for y0 in (0..height).step_by(64) {
                for x0 in (0..width).step_by(64) {
                    blocks.push(CodeBlock {
                        x0,
                        y0,
                        x1: (x0 + 64).min(width),
                        y1: (y0 + 64).min(height),
                        zero_bitplanes: 0,
                        passes: 0,
                        data: Vec::new(),
                    });
                }
            }
            bands.push(Band {
                component,
                resolution,
                kind,
                x0: 0,
                y0: 0,
                x1: width,
                y1: height,
                columns,
                rows,
                retained: resolution <= cod.levels - discard_levels,
                blocks,
            });
        }
    }
    Ok(bands)
}
