//! Tier-1 decoding of one code-block, T.800 (08/2002) Annex D, code-block style 0
//! (no bypass, no resets, one terminated segment, no causal stripes).
//!
//! Magnitudes are kept with one fractional bit: a coefficient that becomes
//! significant in bit-plane `p` is set to 1.5·2^p (stored as 3·2^p), and each
//! refinement in plane `p` moves it by ±0.5·2^p (stored as ±2^p). That is the
//! mid-point reconstruction (r = 1/2) of E.1.1.2; the caller multiplies by Δb/2.
use crate::geometry::BandKind;
use crate::mq::{Mq, CTX_RL, CTX_UNI};
use crate::JpxError;
use alloc::vec::Vec;

const SIG: u8 = 1;
const NEG: u8 = 2;
const VISITED: u8 = 4;
const REFINED: u8 = 8;

const CTX_SIGN: usize = 9;
const CTX_MAG: usize = 14;

/// Neighbour mask bits: significance of W, E, N, S, NW, NE, SW, SE, then the
/// sign (negative) of W, E, N, S.
const W_SIG: u16 = 1;
const E_SIG: u16 = 2;
const N_SIG: u16 = 4;
const S_SIG: u16 = 8;
const NW_SIG: u16 = 16;
const NE_SIG: u16 = 32;
const SW_SIG: u16 = 64;
const SE_SIG: u16 = 128;
const W_NEG: u16 = 256;
const E_NEG: u16 = 512;
const N_NEG: u16 = 1024;
const S_NEG: u16 = 2048;

const fn bit(m: usize, b: usize) -> u8 {
    ((m >> b) & 1) as u8
}

/// Zero-coding context for every neighbour mask, T.800 Table D.1.
const fn zc_table(kind: u8) -> [u8; 256] {
    let mut t = [0u8; 256];
    let mut m = 0;
    while m < 256 {
        let mut h = bit(m, 0) + bit(m, 1);
        let mut v = bit(m, 2) + bit(m, 3);
        let d = bit(m, 4) + bit(m, 5) + bit(m, 6) + bit(m, 7);
        if kind == 1 {
            let x = h;
            h = v;
            v = x;
        }
        t[m] = if kind == 2 {
            let hv = h + v;
            if d >= 3 {
                8
            } else if d == 2 {
                if hv >= 1 {
                    7
                } else {
                    6
                }
            } else if d == 1 {
                if hv >= 2 {
                    5
                } else if hv == 1 {
                    4
                } else {
                    3
                }
            } else if hv >= 2 {
                2
            } else {
                hv
            }
        } else if h == 2 {
            8
        } else if h == 1 {
            if v >= 1 {
                7
            } else if d >= 1 {
                6
            } else {
                5
            }
        } else if v == 2 {
            4
        } else if v == 1 {
            3
        } else if d >= 2 {
            2
        } else {
            d
        };
        m += 1;
    }
    t
}
/// Indexed by 0 = LL/LH, 1 = HL (H and V swapped), 2 = HH.
static ZC: [[u8; 256]; 3] = [zc_table(0), zc_table(1), zc_table(2)];

struct Block<'a> {
    w: usize,
    h: usize,
    stride: usize,
    flags: Vec<u8>,
    masks: Vec<u16>,
    zc: &'static [u8; 256],
    values: &'a mut [i32],
}

impl Block<'_> {
    /// Index into `flags` (one-sample border on every side).
    fn at(&self, x: usize, y: usize) -> usize {
        (y + 1) * self.stride + x + 1
    }
    fn flag(&self, i: usize) -> u8 {
        self.flags[i]
    }
    fn any_neighbour(&self, i: usize) -> bool {
        self.masks[i] & 0xFF != 0
    }
    /// Zero-coding context, T.800 Table D.1.
    fn zc(&self, i: usize) -> usize {
        usize::from(self.zc[usize::from(self.masks[i] & 0xFF)])
    }
    /// Sign context and XOR bit, T.800 Tables D.2 and D.3.
    fn sign_context(&self, i: usize) -> (usize, u8) {
        let m = self.masks[i];
        let side = |sig: u16, neg: u16| -> i8 {
            if m & sig == 0 {
                0
            } else if m & neg != 0 {
                -1
            } else {
                1
            }
        };
        let h = (side(W_SIG, W_NEG) + side(E_SIG, E_NEG)).clamp(-1, 1);
        let v = (side(N_SIG, N_NEG) + side(S_SIG, S_NEG)).clamp(-1, 1);
        let (label, xor) = match (h, v) {
            (1, 1) => (4, 0),
            (1, 0) => (3, 0),
            (1, -1) => (2, 0),
            (0, 1) => (1, 0),
            (0, 0) => (0, 0),
            (0, -1) => (1, 1),
            (-1, 1) => (2, 1),
            (-1, 0) => (3, 1),
            _ => (4, 1),
        };
        (CTX_SIGN + label, xor)
    }
    fn become_significant(&mut self, mq: &mut Mq<'_>, x: usize, y: usize, plane: u32) {
        let i = self.at(x, y);
        let (cx, xor) = self.sign_context(i);
        let negative = mq.decode(cx) ^ xor;
        self.flags[i] |= SIG | if negative == 1 { NEG } else { 0 };
        let neg = negative == 1;
        let s = self.stride;
        self.masks[i - 1] |= E_SIG | if neg { E_NEG } else { 0 };
        self.masks[i + 1] |= W_SIG | if neg { W_NEG } else { 0 };
        self.masks[i - s] |= S_SIG | if neg { S_NEG } else { 0 };
        self.masks[i + s] |= N_SIG | if neg { N_NEG } else { 0 };
        self.masks[i - s - 1] |= SE_SIG;
        self.masks[i - s + 1] |= SW_SIG;
        self.masks[i + s - 1] |= NE_SIG;
        self.masks[i + s + 1] |= NW_SIG;
        let magnitude = 3i32 << plane;
        if let Some(v) = self.values.get_mut(y * self.w + x) {
            *v = if negative == 1 { -magnitude } else { magnitude };
        }
    }
    fn mark(&mut self, i: usize, bits: u8) {
        if let Some(f) = self.flags.get_mut(i) {
            *f |= bits;
        }
    }
    /// Stripe scan order of D.1: stripes of four rows, column by column.
    fn stripes(w: usize, h: usize) -> impl Iterator<Item = (usize, usize)> {
        (0..h)
            .step_by(4)
            .flat_map(move |y0| (0..w).map(move |x| (y0, x)))
    }

    fn significance_pass(&mut self, mq: &mut Mq<'_>, plane: u32) {
        for (y0, x) in Self::stripes(self.w, self.h) {
            for y in y0..(y0 + 4).min(self.h) {
                let i = self.at(x, y);
                if self.flag(i) & SIG != 0 || !self.any_neighbour(i) {
                    continue;
                }
                let cx = self.zc(i);
                self.mark(i, VISITED);
                if mq.decode(cx) == 1 {
                    self.become_significant(mq, x, y, plane);
                }
            }
        }
    }

    fn refinement_pass(&mut self, mq: &mut Mq<'_>, plane: u32) {
        for (y0, x) in Self::stripes(self.w, self.h) {
            for y in y0..(y0 + 4).min(self.h) {
                let i = self.at(x, y);
                let f = self.flag(i);
                if f & SIG == 0 || f & VISITED != 0 {
                    continue;
                }
                let cx = if f & REFINED != 0 {
                    CTX_MAG + 2
                } else if self.any_neighbour(i) {
                    CTX_MAG + 1
                } else {
                    CTX_MAG
                };
                let bit = mq.decode(cx);
                self.mark(i, REFINED);
                let step = 1i32 << plane;
                if let Some(v) = self.values.get_mut(y * self.w + x) {
                    let delta = if bit == 1 { step } else { -step };
                    *v += if *v < 0 { -delta } else { delta };
                }
            }
        }
    }

    fn cleanup_pass(&mut self, mq: &mut Mq<'_>, plane: u32) {
        for (y0, x) in Self::stripes(self.w, self.h) {
            let mut start = y0;
            let full = y0 + 4 <= self.h;
            if full
                && (y0..y0 + 4).all(|y| {
                    let i = self.at(x, y);
                    self.flag(i) & (SIG | VISITED) == 0 && !self.any_neighbour(i)
                })
            {
                if mq.decode(CTX_RL) == 0 {
                    continue;
                }
                let run = usize::from(mq.decode(CTX_UNI) << 1 | mq.decode(CTX_UNI));
                let y = y0 + run;
                self.become_significant(mq, x, y, plane);
                start = y + 1;
            }
            for y in start..(y0 + 4).min(self.h) {
                let i = self.at(x, y);
                if self.flag(i) & (SIG | VISITED) != 0 {
                    continue;
                }
                let cx = self.zc(i);
                if mq.decode(cx) == 1 {
                    self.become_significant(mq, x, y, plane);
                }
            }
        }
        for f in &mut self.flags {
            *f &= !VISITED;
        }
    }
}

/// Decodes `passes` coding passes of a `w`×`h` code-block whose most significant
/// bit-plane is `planes - 1`. `values` receives `w·h` signed magnitudes with one
/// fractional bit, row-major.
pub(crate) fn decode_block(
    data: &[u8],
    w: usize,
    h: usize,
    kind: BandKind,
    planes: u8,
    passes: u8,
    values: &mut [i32],
) -> Result<(), JpxError> {
    if values.len() != w * h {
        return Err(JpxError::Malformed("code-block buffer"));
    }
    values.fill(0);
    if passes == 0 {
        return Ok(());
    }
    if planes == 0 || planes > 29 {
        return Err(JpxError::Malformed("code-block bit-planes"));
    }
    if u32::from(passes) > 3 * u32::from(planes) - 2 {
        return Err(JpxError::Malformed("code-block passes"));
    }
    let stride = w + 2;
    let mut flags = Vec::new();
    flags
        .try_reserve_exact(stride * (h + 2))
        .map_err(|_| JpxError::Limit("tier-1 flags"))?;
    flags.resize(stride * (h + 2), 0);
    let mut masks = Vec::new();
    masks
        .try_reserve_exact(stride * (h + 2))
        .map_err(|_| JpxError::Limit("tier-1 masks"))?;
    masks.resize(stride * (h + 2), 0u16);
    let mut block = Block {
        w,
        h,
        stride,
        flags,
        masks,
        zc: &ZC[match kind {
            BandKind::Hl => 1,
            BandKind::Hh => 2,
            _ => 0,
        }],
        values,
    };
    let mut mq = Mq::new(data);
    let mut plane = u32::from(planes) - 1;
    block.cleanup_pass(&mut mq, plane);
    let mut done = 1;
    while done < passes && plane > 0 {
        plane -= 1;
        for pass in 0..3 {
            if done == passes {
                break;
            }
            match pass {
                0 => block.significance_pass(&mut mq, plane),
                1 => block.refinement_pass(&mut mq, plane),
                _ => block.cleanup_pass(&mut mq, plane),
            }
            done += 1;
        }
    }
    Ok(())
}
