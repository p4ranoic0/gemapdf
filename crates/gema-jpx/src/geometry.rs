//! Unsubsampled tile-component geometry, T.800 (08/2002) B.3–B.7.
//! Band offsets follow (B-15); code-block partitions are anchored at (0,0).
use crate::{
    markers::{Bounds, Header},
    Feature, JpxError,
};
use alloc::vec::Vec;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BandKind {
    Ll,
    Hl,
    Lh,
    Hh,
}
#[derive(Debug)]
pub(crate) struct CodeBlock {
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
    pub zero_bitplanes: u8,
    pub passes: u8,
    pub lblock: u8,
    pub data: Vec<u8>,
}
// Band bounds are read only by the geometry tests; blocks carry their own.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug)]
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
    tile: Bounds,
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
    let requested = tile.reduced(discard_levels);
    let lowest = tile.reduced(cod.levels);
    // Keep degenerate decompositions outside the verified profile when their
    // lowest resolution is empty but reconstruction would produce samples.
    // A tile empty at the requested reduction still consumes its packets.
    if requested.width() != 0
        && requested.height() != 0
        && (lowest.width() == 0 || lowest.height() == 0)
    {
        return Err(JpxError::Unsupported(Feature::DecompositionLevels));
    }
    // PCRL/CPRL merge spatial positions across resolutions. The simplified
    // one-precinct iterator requires their first sample positions to agree.
    // LRCP, RLCP and RPCL do not merge resolutions on a spatial axis.
    let alignment = 1 << cod.levels;
    if matches!(header.cod.progression, 3 | 4)
        && (!tile.x0.is_multiple_of(alignment) || !tile.y0.is_multiple_of(alignment))
    {
        return Err(JpxError::Unsupported(Feature::Progression));
    }
    let (bw, bh) = (cod.block_width, cod.block_height);
    if !matches!(bw, 32 | 64) || !matches!(bh, 32 | 64) {
        return Err(JpxError::Unsupported(Feature::CodeBlockSize));
    }
    let mut bands = Vec::new();
    bands
        .try_reserve_exact(1 + 3 * usize::from(cod.levels))
        .map_err(|_| JpxError::Limit("band allocation"))?;
    for resolution in 0..=cod.levels {
        let bounds = tile.reduced(cod.levels - resolution);
        if (bounds.x0 < bounds.x1 && bounds.x0 / 32768 != (bounds.x1 - 1) / 32768)
            || (bounds.y0 < bounds.y1 && bounds.y0 / 32768 != (bounds.y1 - 1) / 32768)
        {
            return Err(JpxError::Unsupported(Feature::Precincts));
        }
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
            let x0 = extent(tile.x0, high_x);
            let y0 = extent(tile.y0, high_y);
            let x1 = extent(tile.x1, high_x);
            let y1 = extent(tile.y1, high_y);
            let columns = if x0 == x1 {
                0
            } else {
                x1.div_ceil(bw) - x0 / bw
            };
            let rows = if y0 == y1 {
                0
            } else {
                y1.div_ceil(bh) - y0 / bh
            };
            let count = usize::try_from(u64::from(columns) * u64::from(rows))
                .map_err(|_| JpxError::Limit("code-block count"))?;
            let mut blocks = Vec::new();
            blocks
                .try_reserve_exact(count)
                .map_err(|_| JpxError::Limit("code-block allocation"))?;
            for by in 0..rows {
                for bx in 0..columns {
                    let block_x0 = (x0 / bw + bx) * bw;
                    let block_y0 = (y0 / bh + by) * bh;
                    blocks.push(CodeBlock {
                        x0: block_x0.max(x0),
                        y0: block_y0.max(y0),
                        x1: block_x0.saturating_add(bw).min(x1),
                        y1: block_y0.saturating_add(bh).min(y1),
                        zero_bitplanes: 0,
                        passes: 0,
                        lblock: 3,
                        data: Vec::new(),
                    });
                }
            }
            bands.push(Band {
                component,
                resolution,
                kind,
                x0,
                y0,
                x1,
                y1,
                columns,
                rows,
                retained: resolution <= cod.levels - discard_levels,
                blocks,
            });
        }
    }
    Ok(bands)
}
