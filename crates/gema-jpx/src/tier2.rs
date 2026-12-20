//! Quality-layer packets with one precinct per resolution, T.800 B.9–B.12.
use crate::{geometry::Band, markers::Header, tagtree::TagTree, JpxError};
use alloc::vec::Vec;

pub(crate) struct PacketBits<'a> {
    data: &'a [u8],
    pos: usize,
    byte: u8,
    remaining: u8,
    previous_ff: bool,
    #[cfg(test)]
    count: usize,
}
impl<'a> PacketBits<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            byte: 0,
            remaining: 0,
            previous_ff: false,
            #[cfg(test)]
            count: 0,
        }
    }
    pub fn bit(&mut self) -> Result<u8, JpxError> {
        if self.remaining == 0 {
            let byte = *self.data.get(self.pos).ok_or(JpxError::Truncated)?;
            if self.previous_ff && byte & 0x80 != 0 {
                return Err(JpxError::Malformed("packet stuffing"));
            }
            self.remaining = if self.previous_ff { 7 } else { 8 };
            self.previous_ff = byte == 0xff;
            self.byte = byte;
            self.pos += 1;
        }
        self.remaining -= 1;
        #[cfg(test)]
        {
            self.count += 1;
        }
        Ok((self.byte >> self.remaining) & 1)
    }
    pub fn read(&mut self, n: u8) -> Result<u32, JpxError> {
        if n > 32 {
            return Err(JpxError::Malformed("packet length bits"));
        }
        let mut value = 0;
        for _ in 0..n {
            value = (value << 1) | u32::from(self.bit()?);
        }
        Ok(value)
    }
    #[cfg(test)]
    pub fn bits_read(&self) -> usize {
        self.count
    }
    pub fn finish(mut self) -> Result<usize, JpxError> {
        // B.10.1: even a header ending exactly in FF needs the following stuffed zero.
        if self.previous_ff {
            self.remaining = 0;
            self.bit()?;
        }
        Ok(self.pos)
    }
}
fn passes(bits: &mut PacketBits<'_>) -> Result<u8, JpxError> {
    if bits.bit()? == 0 {
        return Ok(1);
    }
    if bits.bit()? == 0 {
        return Ok(2);
    }
    let n = bits.read(2)? as u8;
    if n != 3 {
        return Ok(3 + n);
    }
    let n = bits.read(5)? as u8;
    if n != 31 {
        return Ok(6 + n);
    }
    let n = 37 + bits.read(7)? as u8;
    if n > 109 {
        return Err(JpxError::Malformed("coding passes"));
    }
    Ok(n)
}
struct PacketState {
    inclusion: TagTree,
    zeros: TagTree,
}

fn packet_states(bands: &mut [Band]) -> Result<Vec<PacketState>, JpxError> {
    let mut states = Vec::new();
    states
        .try_reserve_exact(bands.len())
        .map_err(|_| JpxError::Limit("packet states allocation"))?;
    for band in bands {
        for block in &mut band.blocks {
            block.passes = 0;
            block.zero_bitplanes = 0;
            block.lblock = 3;
            block.data.clear();
        }
        states.push(PacketState {
            inclusion: TagTree::new(band.columns, band.rows)?,
            zeros: TagTree::new(band.columns, band.rows)?,
        });
    }
    Ok(states)
}

fn packet(
    data: &[u8],
    bands: &mut [Band],
    states: &mut [PacketState],
    layer: u16,
    resolution: u8,
    component: u8,
) -> Result<usize, JpxError> {
    let count = bands
        .iter()
        .filter(|b| b.resolution == resolution && b.component == component)
        .try_fold(0usize, |n, b| {
            n.checked_add(b.blocks.len())
                .ok_or(JpxError::Limit("packet blocks"))
        })?;
    let mut lengths = Vec::new();
    lengths
        .try_reserve_exact(count)
        .map_err(|_| JpxError::Limit("packet lengths allocation"))?;
    let mut bits = PacketBits::new(data);
    let present = bits.bit()? != 0;
    // B.10.4: trees and Lblock persist across layers. Once included, a
    // code-block uses a single inclusion bit instead of the tag tree.
    for (band, state) in bands
        .iter_mut()
        .zip(states)
        .filter(|(b, _)| b.resolution == resolution && b.component == component)
    {
        for (i, block) in band.blocks.iter_mut().enumerate() {
            let first = block.passes == 0;
            let included = present
                && if first {
                    state.inclusion.decode(i, layer + 1, &mut bits)?
                } else {
                    bits.bit()? != 0
                };
            if !included {
                lengths.push(0);
                continue;
            }
            if first {
                let mut zbp = None;
                for threshold in 1..=38 {
                    if state.zeros.decode(i, threshold, &mut bits)? {
                        zbp = Some((threshold - 1) as u8);
                        break;
                    }
                }
                block.zero_bitplanes = zbp.ok_or(JpxError::Malformed("zero bitplanes"))?;
            }
            let added = passes(&mut bits)?;
            block.passes = block
                .passes
                .checked_add(added)
                .filter(|&n| n <= 109)
                .ok_or(JpxError::Malformed("coding passes"))?;
            while bits.bit()? != 0 {
                block.lblock += 1;
                if block.lblock > 32 {
                    return Err(JpxError::Malformed("Lblock"));
                }
            }
            // B.10.7.1: floor(log2(passes)), e.g. 9 passes add three length bits.
            let length_bits = block.lblock + added.ilog2() as u8;
            let len = usize::try_from(bits.read(length_bits)?)
                .map_err(|_| JpxError::Limit("code-block length"))?;
            lengths.push(len);
        }
    }
    let mut pos = bits.finish()?;
    let end = lengths
        .iter()
        .try_fold(pos, |n, &len| n.checked_add(len).ok_or(JpxError::Truncated))?;
    data.get(pos..end).ok_or(JpxError::Truncated)?;
    let mut lengths = lengths.into_iter();
    for band in bands
        .iter_mut()
        .filter(|b| b.resolution == resolution && b.component == component)
    {
        for block in &mut band.blocks {
            let len = lengths
                .next()
                .ok_or(JpxError::Malformed("packet block count"))?;
            let end = pos.checked_add(len).ok_or(JpxError::Truncated)?;
            let codeword = data.get(pos..end).ok_or(JpxError::Truncated)?;
            if codeword.last() == Some(&0xff) {
                return Err(JpxError::Malformed("codeword ends in FF"));
            }
            if band.retained {
                block
                    .data
                    .try_reserve_exact(len)
                    .map_err(|_| JpxError::Limit("codeword allocation"))?;
                block.data.extend_from_slice(codeword);
            }
            pos = end;
        }
    }
    Ok(pos)
}
pub(crate) fn read_packets(
    tile_body: &[u8],
    header: &Header,
    bands: &mut [Band],
) -> Result<usize, JpxError> {
    let mut pos = 0usize;
    let mut states = packet_states(bands)?;
    let max_levels = header
        .component_cod
        .iter()
        .map(|c| c.levels)
        .max()
        .ok_or(JpxError::Malformed("missing components"))?;
    // Geometry accepts one precinct per tile/resolution and checks alignment
    // for the spatial orders that merge resolutions. The precinct loop then
    // disappears; PCRL and CPRL reduce to component, resolution, layer.
    let order = match header.cod.progression {
        0 => [0, 1, 2],     // LRCP
        1 => [1, 0, 2],     // RLCP
        2 => [1, 2, 0],     // RPCL
        3 | 4 => [2, 1, 0], // PCRL, CPRL
        _ => return Err(JpxError::Unsupported(crate::Feature::Progression)),
    };
    let sizes = [
        header.cod.layers,
        u16::from(max_levels) + 1,
        u16::from(header.siz.components),
    ];
    let mut index = [0u16; 3];
    for first in 0..sizes[order[0]] {
        index[order[0]] = first;
        for second in 0..sizes[order[1]] {
            index[order[1]] = second;
            for third in 0..sizes[order[2]] {
                index[order[2]] = third;
                let [layer, resolution, component] = index;
                let (resolution, component) = (resolution as u8, component as u8);
                let cod = header
                    .component_cod
                    .get(usize::from(component))
                    .ok_or(JpxError::Malformed("packet component"))?;
                if resolution > cod.levels {
                    continue;
                }
                let data = tile_body.get(pos..).ok_or(JpxError::Truncated)?;
                pos = pos
                    .checked_add(packet(
                        data,
                        bands,
                        &mut states,
                        layer,
                        resolution,
                        component,
                    )?)
                    .ok_or(JpxError::Limit("packet position"))?;
            }
        }
    }
    if pos != tile_body.len() {
        return Err(JpxError::Malformed("trailing tile data"));
    }
    Ok(pos)
}

#[cfg(test)]
mod tests {
    use super::*;
    // Byte-packing helper for synthetic parser edge cases, not a reference encoder.
    fn packed(code: &str) -> Vec<u8> {
        let mut out = Vec::new();
        let mut byte = 0u8;
        let mut available = 8;
        for ch in code.bytes() {
            if ch == b' ' {
                continue;
            }
            assert!(ch == b'0' || ch == b'1');
            available -= 1;
            byte |= (ch - b'0') << available;
            if available == 0 {
                out.push(byte);
                available = if byte == 0xff { 7 } else { 8 };
                byte = 0;
            }
        }
        if available != 8 {
            out.push(byte);
        }
        out
    }
    #[test]
    fn coding_pass_codewords_and_stuffing() {
        // T.800 (08/2002), B.10.6 Table B.4, printed p.56.
        // Same official ITU PDF cited by tag_tree_example.
        for (code, expected) in [
            ("0", 1),
            ("10", 2),
            ("1100", 3),
            ("1101", 4),
            ("1110", 5),
            ("1111 00000", 6),
            ("1111 11110", 36),
            ("1111 11111 0000000", 37),
            ("1111 11111 1001000", 109),
        ] {
            let bytes = packed(code);
            assert_eq!(passes(&mut PacketBits::new(&bytes)).unwrap(), expected);
        }
        let bytes = packed("1111 11111 1111111");
        assert!(passes(&mut PacketBits::new(&bytes)).is_err()); // 164 exceeds Annex D's maximum 109.
        let mut bits = PacketBits::new(&[0xff, 0x80]);
        assert_eq!(bits.read(8).unwrap(), 255);
        assert!(bits.bit().is_err());
        let mut bits = PacketBits::new(&[0xff]);
        assert_eq!(bits.read(8).unwrap(), 255);
        assert!(bits.finish().is_err());
        let mut bits = PacketBits::new(&[0xff, 0]);
        assert_eq!(bits.read(8).unwrap(), 255);
        assert_eq!(bits.finish().unwrap(), 2);
    }
    fn tiny_header() -> Header {
        let raw =
            crate::boxes::codestream(include_bytes!("../tests/fixtures/tiny-1x1.jp2")).unwrap();
        crate::markers::parse_main_header(raw, &crate::Limits::default()).unwrap()
    }
    #[test]
    fn empty_packets_and_absent_blocks() {
        let header = tiny_header();
        for byte in [0x00, 0x80] {
            // Empty packet; present packet with no included block.
            let mut bands = Vec::new();
            for c in 0..3 {
                bands.extend(
                    crate::geometry::code_blocks(&header, header.siz.bounds(), c, 0).unwrap(),
                );
            }
            assert_eq!(read_packets(&[byte; 3], &header, &mut bands).unwrap(), 3);
            assert!(bands
                .iter()
                .flat_map(|b| &b.blocks)
                .all(|b| b.passes == 0 && b.data.is_empty()));
        }
    }
    #[test]
    fn packet_lengths_are_bounded_before_copying() {
        let header = tiny_header();
        // One included block, no missing planes, one pass, Lblock=32, length=u32::MAX.
        let body = packed(&alloc::format!(
            "1110 {}0 {}",
            "1".repeat(29),
            "1".repeat(32)
        ));
        let mut bands = crate::geometry::code_blocks(&header, header.siz.bounds(), 0, 0).unwrap();
        let mut states = packet_states(&mut bands).unwrap();
        assert_eq!(
            packet(&body, &mut bands, &mut states, 0, 0, 0).unwrap_err(),
            JpxError::Truncated
        );
        assert!(bands
            .iter()
            .flat_map(|b| &b.blocks)
            .all(|b| b.data.capacity() == 0));
        let body = packed(&alloc::format!("1110 {}", "1".repeat(30)));
        let mut states = packet_states(&mut bands).unwrap();
        assert_eq!(
            packet(&body, &mut bands, &mut states, 0, 0, 0).unwrap_err(),
            JpxError::Malformed("Lblock")
        );
    }
}
