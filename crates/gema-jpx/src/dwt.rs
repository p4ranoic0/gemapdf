//! Inverse 9/7 and reversible 5/3 lifting, T.800 F.3.8, with
//! whole-sample symmetric extension and absolute tile-component parity.
use crate::markers::Bounds;
use alloc::vec::Vec;

const ALPHA: f32 = -1.586_134_3;
const BETA: f32 = -0.052_980_118;
const GAMMA: f32 = 0.882_911_1;
const DELTA: f32 = 0.443_506_87;
const K: f32 = 1.230_174_1;

/// One lifting step on the samples of `parity`, with the symmetric extension
/// X(−1) = X(1) and X(n) = X(n−2) handled at the two ends only.
fn lift(x: &mut [f32], parity: usize, coeff: f32) {
    let n = x.len();
    let mut i = parity;
    if i == 0 {
        x[0] -= coeff * (x[1] + x[1]);
        i = 2;
    }
    while i + 1 < n {
        x[i] -= coeff * (x[i - 1] + x[i + 1]);
        i += 2;
    }
    if i < n {
        x[i] -= coeff * (x[i - 1] + x[n - 2]);
    }
}

/// 1D_SR on an interleaved signal; `low` is the local parity of global even samples.
fn synthesize(x: &mut [f32], low: usize, wavelet: u8) {
    if wavelet == 1 {
        synthesize_rows(x, x.len(), 1, low, wavelet);
        return;
    }
    if x.len() < 2 {
        return;
    }
    for (i, value) in x.iter_mut().enumerate() {
        *value *= if i % 2 == low { K } else { 1.0 / K };
    }
    lift(x, low, DELTA);
    lift(x, 1 - low, GAMMA);
    lift(x, low, BETA);
    lift(x, 1 - low, ALPHA);
}

/// 2D_SR of one level on the top-left `w`×`h` region of `plane` (row stride
/// `stride`), with low-pass dimensions derived from the reduced absolute bounds
/// (Mallat layout: HL right, LH below, HH bottom-right).
pub(crate) fn synthesize_level(
    plane: &mut [f32],
    stride: usize,
    bounds: Bounds,
    wavelet: u8,
    tmp: &mut Vec<f32>,
) {
    let (w, h) = (bounds.width(), bounds.height());
    if w == 0 || h == 0 {
        return;
    }
    let low_bounds = bounds.reduced(1);
    let (low_w, low_h) = (low_bounds.width(), low_bounds.height());
    let (px, py) = ((bounds.x0 & 1) as usize, (bounds.y0 & 1) as usize);
    tmp.clear();
    tmp.resize(w.max(h), 0.0);
    for y in 0..h {
        let row = &mut plane[y * stride..y * stride + w];
        for i in 0..w {
            tmp[i] = if i % 2 == px {
                row[i / 2]
            } else {
                row[low_w + i / 2]
            };
        }
        synthesize(&mut tmp[..w], px, wavelet);
        row.copy_from_slice(&tmp[..w]);
    }
    // Columns in strips: the lifting runs on whole rows of the strip, so memory is
    // read in order instead of one sample per row.
    const STRIP: usize = 32;
    let mut x0 = 0;
    while x0 < w {
        let sw = STRIP.min(w - x0);
        tmp.clear();
        tmp.resize(h * sw, 0.0);
        for i in 0..h {
            let src = if i % 2 == py { i / 2 } else { low_h + i / 2 };
            tmp[i * sw..(i + 1) * sw]
                .copy_from_slice(&plane[src * stride + x0..src * stride + x0 + sw]);
        }
        synthesize_rows(tmp, h, sw, py, wavelet);
        for i in 0..h {
            plane[i * stride + x0..i * stride + x0 + sw]
                .copy_from_slice(&tmp[i * sw..(i + 1) * sw]);
        }
        x0 += sw;
    }
}

/// 1D_SR applied down the rows of an `n`×`width` block: every column is one signal.
fn synthesize_rows(t: &mut [f32], n: usize, width: usize, low: usize, wavelet: u8) {
    if wavelet == 1 && n == 1 && low == 1 {
        for v in t {
            *v = (*v as i64 / 2) as f32;
        }
        return;
    }
    if n < 2 {
        return;
    }
    let reflect = |i: isize| -> usize {
        let last = n as isize - 1;
        let i = if i < 0 { -i } else { i };
        (if i > last { 2 * last - i } else { i }).clamp(0, last) as usize
    };
    if wavelet == 1 {
        // Inverse update on low samples, then inverse prediction on high.
        // Euclidean division gives the normative floor for negative values.
        for parity in [low, 1 - low] {
            for i in (parity..n).step_by(2) {
                let (a, b) = (reflect(i as isize - 1), reflect(i as isize + 1));
                for x in 0..width {
                    let sum = t[a * width + x] as i64 + t[b * width + x] as i64;
                    let value = t[i * width + x] as i64;
                    t[i * width + x] = if parity == low {
                        value - (sum + 2).div_euclid(4)
                    } else {
                        value + sum.div_euclid(2)
                    } as f32;
                }
            }
        }
        return;
    }
    for i in 0..n {
        let k = if i % 2 == low { K } else { 1.0 / K };
        for v in &mut t[i * width..(i + 1) * width] {
            *v *= k;
        }
    }
    for (parity, coeff) in [
        (low, DELTA),
        (1 - low, GAMMA),
        (low, BETA),
        (1 - low, ALPHA),
    ] {
        let mut i = parity;
        while i < n {
            let (a, b) = (reflect(i as isize - 1), reflect(i as isize + 1));
            for x in 0..width {
                let s = t[a * width + x] + t[b * width + x];
                t[i * width + x] -= coeff * s;
            }
            i += 2;
        }
    }
}

/// Inverse irreversible component transform (ICT), T.800 G.3.
pub(crate) fn inverse_ict(y: &mut [f32], cb: &mut [f32], cr: &mut [f32]) {
    for ((y, cb), cr) in y.iter_mut().zip(cb.iter_mut()).zip(cr.iter_mut()) {
        let (l, u, v) = (*y, *cb, *cr);
        *y = l + 1.402 * v;
        *cb = l - 0.344_13 * u - 0.714_14 * v;
        *cr = l + 1.772 * u;
    }
}

/// Inverse reversible component transform (RCT), T.800 G.2.
pub(crate) fn inverse_rct(y: &mut [f32], cb: &mut [f32], cr: &mut [f32]) {
    for ((y, cb), cr) in y.iter_mut().zip(cb.iter_mut()).zip(cr.iter_mut()) {
        let (l, u, v) = (*y as i64, *cb as i64, *cr as i64);
        let g = l - (u + v).div_euclid(4);
        *y = (v + g) as f32;
        *cb = g as f32;
        *cr = (u + g) as f32;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Forward 9/7 (F.4.8.2) only to test the inverse: analysis then synthesis
    /// must give the signal back.
    fn analyze(x: &mut [f32]) {
        let n = x.len();
        let reflect = |i: isize| -> usize {
            let last = n as isize - 1;
            let mut i = if i < 0 { -i } else { i };
            if i > last {
                i = 2 * last - i;
            }
            i as usize
        };
        let lift = |x: &mut [f32], parity: usize, coeff: f32| {
            let mut i = parity;
            while i < n {
                let a = x[reflect(i as isize - 1)];
                let b = x[reflect(i as isize + 1)];
                x[i] += coeff * (a + b);
                i += 2;
            }
        };
        lift(x, 1, ALPHA);
        lift(x, 0, BETA);
        lift(x, 1, GAMMA);
        lift(x, 0, DELTA);
        for (i, v) in x.iter_mut().enumerate() {
            *v *= if i % 2 == 0 { 1.0 / K } else { K };
        }
    }

    #[test]
    fn synthesis_inverts_analysis() {
        for n in [2usize, 3, 4, 5, 9, 64, 65, 131] {
            let signal: Vec<f32> = (0..n).map(|i| ((i * 37 + 11) % 97) as f32 - 40.0).collect();
            let mut x = signal.clone();
            analyze(&mut x);
            synthesize(&mut x, 0, 0);
            for (a, b) in signal.iter().zip(&x) {
                assert!((a - b).abs() < 1e-3, "n={n}: {a} vs {b}");
            }
        }
    }
}
