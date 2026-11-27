//! Irreversible 9/7 inverse wavelet transform, T.800 (08/2002) F.3.8.2, by lifting,
//! with whole-sample symmetric extension (F.3.7). Zero origin: low-pass samples sit
//! at even positions.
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

/// 1D_SR on an interleaved signal (even = low-pass, odd = high-pass).
fn synthesize(x: &mut [f32]) {
    if x.len() < 2 {
        return;
    }
    for pair in x.chunks_mut(2) {
        pair[0] *= K;
        if let Some(h) = pair.get_mut(1) {
            *h *= 1.0 / K;
        }
    }
    lift(x, 0, DELTA);
    lift(x, 1, GAMMA);
    lift(x, 0, BETA);
    lift(x, 1, ALPHA);
}

/// 2D_SR of one level on the top-left `w`×`h` region of `plane` (row stride
/// `stride`), whose low-pass half occupies the top-left `ceil(w/2)`×`ceil(h/2)`
/// (Mallat layout: HL right, LH below, HH bottom-right).
pub(crate) fn synthesize_level(
    plane: &mut [f32],
    stride: usize,
    w: usize,
    h: usize,
    tmp: &mut Vec<f32>,
) {
    let low_w = w.div_ceil(2);
    let low_h = h.div_ceil(2);
    tmp.clear();
    tmp.resize(w.max(h), 0.0);
    for y in 0..h {
        let row = &mut plane[y * stride..y * stride + w];
        for i in 0..w {
            tmp[i] = if i % 2 == 0 {
                row[i / 2]
            } else {
                row[low_w + i / 2]
            };
        }
        synthesize(&mut tmp[..w]);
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
            let src = if i % 2 == 0 { i / 2 } else { low_h + i / 2 };
            tmp[i * sw..(i + 1) * sw]
                .copy_from_slice(&plane[src * stride + x0..src * stride + x0 + sw]);
        }
        synthesize_rows(tmp, h, sw);
        for i in 0..h {
            plane[i * stride + x0..i * stride + x0 + sw]
                .copy_from_slice(&tmp[i * sw..(i + 1) * sw]);
        }
        x0 += sw;
    }
}

/// 1D_SR applied down the rows of an `n`×`width` block: every column is one signal.
fn synthesize_rows(t: &mut [f32], n: usize, width: usize) {
    if n < 2 {
        return;
    }
    let reflect = |i: isize| -> usize {
        let last = n as isize - 1;
        let i = if i < 0 { -i } else { i };
        (if i > last { 2 * last - i } else { i }).clamp(0, last) as usize
    };
    for i in 0..n {
        let k = if i % 2 == 0 { K } else { 1.0 / K };
        for v in &mut t[i * width..(i + 1) * width] {
            *v *= k;
        }
    }
    for (parity, coeff) in [(0, DELTA), (1, GAMMA), (0, BETA), (1, ALPHA)] {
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
            synthesize(&mut x);
            for (a, b) in signal.iter().zip(&x) {
                assert!((a - b).abs() < 1e-3, "n={n}: {a} vs {b}");
            }
        }
    }
}
