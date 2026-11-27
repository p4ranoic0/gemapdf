//! MQ arithmetic decoder, T.800 (08/2002) Annex C, with the non-inverted register
//! convention of the software decoder (C counts up from the LPS sub-interval).
//! Past the end of the segment every byte reads as 0xFF, which is the marker
//! padding of C.3.4: the decoder keeps producing decisions without reading.

/// Probability estimation table, T.800 Table C.2: (Qe, NMPS, NLPS, SWITCH).
const TABLE: [(u32, u8, u8, bool); 47] = [
    (0x5601, 1, 1, true),
    (0x3401, 2, 6, false),
    (0x1801, 3, 9, false),
    (0x0AC1, 4, 12, false),
    (0x0521, 5, 29, false),
    (0x0221, 38, 33, false),
    (0x5601, 7, 6, true),
    (0x5401, 8, 14, false),
    (0x4801, 9, 14, false),
    (0x3801, 10, 14, false),
    (0x3001, 11, 17, false),
    (0x2401, 12, 18, false),
    (0x1C01, 13, 20, false),
    (0x1601, 29, 21, false),
    (0x5601, 15, 14, true),
    (0x5401, 16, 14, false),
    (0x5101, 17, 15, false),
    (0x4801, 18, 16, false),
    (0x3801, 19, 17, false),
    (0x3401, 20, 18, false),
    (0x3001, 21, 19, false),
    (0x2801, 22, 19, false),
    (0x2401, 23, 20, false),
    (0x2201, 24, 21, false),
    (0x1C01, 25, 22, false),
    (0x1801, 26, 23, false),
    (0x1601, 27, 24, false),
    (0x1401, 28, 25, false),
    (0x1201, 29, 26, false),
    (0x1101, 30, 27, false),
    (0x0AC1, 31, 28, false),
    (0x09C1, 32, 29, false),
    (0x08A1, 33, 30, false),
    (0x0521, 34, 31, false),
    (0x0441, 35, 32, false),
    (0x02A1, 36, 33, false),
    (0x0221, 37, 34, false),
    (0x0141, 38, 35, false),
    (0x0111, 39, 36, false),
    (0x0085, 40, 37, false),
    (0x0049, 41, 38, false),
    (0x0025, 42, 39, false),
    (0x0015, 43, 40, false),
    (0x0009, 44, 41, false),
    (0x0005, 45, 42, false),
    (0x0001, 45, 43, false),
    (0x5601, 46, 46, false),
];

/// Number of contexts used by tier-1 (T.800 Table D.7).
pub(crate) const CONTEXTS: usize = 19;
/// Run-length context.
pub(crate) const CTX_RL: usize = 17;
/// Uniform context.
pub(crate) const CTX_UNI: usize = 18;

#[derive(Clone, Copy)]
struct State {
    index: u8,
    mps: u8,
}

pub(crate) struct Mq<'a> {
    data: &'a [u8],
    pos: usize,
    a: u32,
    c: u32,
    ct: u32,
    states: [State; CONTEXTS],
}

impl<'a> Mq<'a> {
    /// INITDEC plus the initial context states of T.800 Table D.7.
    pub fn new(data: &'a [u8]) -> Self {
        let mut states = [State { index: 0, mps: 0 }; CONTEXTS];
        states[0].index = 4;
        states[CTX_RL].index = 3;
        states[CTX_UNI].index = 46;
        let mut mq = Self {
            data,
            pos: 0,
            a: 0x8000,
            c: 0,
            ct: 0,
            states,
        };
        mq.c = mq.byte(0) << 16;
        mq.byte_in();
        mq.c <<= 7;
        mq.ct -= 7;
        mq.a = 0x8000;
        mq
    }

    fn byte(&self, at: usize) -> u32 {
        u32::from(self.data.get(at).copied().unwrap_or(0xFF))
    }

    fn byte_in(&mut self) {
        if self.byte(self.pos) == 0xFF {
            if self.byte(self.pos + 1) > 0x8F {
                self.c = self.c.wrapping_add(0xFF00);
                self.ct = 8;
            } else {
                self.pos += 1;
                self.c = self.c.wrapping_add(self.byte(self.pos) << 9);
                self.ct = 7;
            }
        } else {
            self.pos += 1;
            self.c = self.c.wrapping_add(self.byte(self.pos) << 8);
            self.ct = 8;
        }
    }

    fn renormalize(&mut self) {
        loop {
            if self.ct == 0 {
                self.byte_in();
            }
            self.a <<= 1;
            self.c <<= 1;
            self.ct -= 1;
            if self.a & 0x8000 != 0 {
                break;
            }
        }
    }

    /// DECODE(CX): one binary decision in context `cx` (`cx < CONTEXTS`).
    pub fn decode(&mut self, cx: usize) -> u8 {
        let Some(state) = self.states.get_mut(cx) else {
            return 0;
        };
        let (qe, nmps, nlps, switch) = TABLE[usize::from(state.index) % TABLE.len()];
        self.a -= qe;
        let d;
        if (self.c >> 16) < qe {
            // LPS sub-interval, with conditional exchange.
            if self.a < qe {
                d = state.mps;
                state.index = nmps;
            } else {
                d = 1 - state.mps;
                if switch {
                    state.mps = 1 - state.mps;
                }
                state.index = nlps;
            }
            self.a = qe;
            self.renormalize();
        } else {
            self.c -= qe << 16;
            if self.a & 0x8000 == 0 {
                if self.a < qe {
                    d = 1 - state.mps;
                    if switch {
                        state.mps = 1 - state.mps;
                    }
                    state.index = nlps;
                } else {
                    d = state.mps;
                    state.index = nmps;
                }
                self.renormalize();
            } else {
                d = state.mps;
            }
        }
        d
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    /// Reference MQ encoder of T.800 C.2 (software convention), only for the
    /// round-trip test: it lets us check the decoder on long random sequences.
    struct Encoder {
        a: u32,
        c: u32,
        ct: u32,
        out: Vec<u8>,
        states: [State; CONTEXTS],
    }
    impl Encoder {
        fn new() -> Self {
            let mut states = [State { index: 0, mps: 0 }; CONTEXTS];
            states[0].index = 4;
            states[CTX_RL].index = 3;
            states[CTX_UNI].index = 46;
            Self {
                a: 0x8000,
                c: 0,
                ct: 12,
                out: alloc::vec![0],
                states,
            }
        }
        /// BYTEOUT (T.800 Figure C.8). `out` starts with a dummy byte playing the
        /// role of the byte before BPST.
        fn byte_out(&mut self) {
            let last = *self.out.last().unwrap();
            if last == 0xFF {
                self.out.push((self.c >> 20) as u8);
                self.c &= 0xFFFFF;
                self.ct = 7;
            } else if self.c < 0x8000000 {
                self.out.push((self.c >> 19) as u8);
                self.c &= 0x7FFFF;
                self.ct = 8;
            } else {
                let b = self.out.last_mut().unwrap();
                *b += 1;
                if *b == 0xFF {
                    self.c &= 0x7FFFFFF;
                    self.out.push((self.c >> 20) as u8);
                    self.c &= 0xFFFFF;
                    self.ct = 7;
                } else {
                    self.out.push((self.c >> 19) as u8);
                    self.c &= 0x7FFFF;
                    self.ct = 8;
                }
            }
        }
        fn renorm(&mut self) {
            loop {
                self.a <<= 1;
                self.c <<= 1;
                self.ct -= 1;
                if self.ct == 0 {
                    self.byte_out();
                }
                if self.a & 0x8000 != 0 {
                    break;
                }
            }
        }
        fn encode(&mut self, cx: usize, d: u8) {
            let s = self.states[cx];
            let (qe, nmps, nlps, switch) = TABLE[usize::from(s.index)];
            if d == s.mps {
                self.a -= qe;
                if self.a & 0x8000 == 0 {
                    if self.a < qe {
                        self.a = qe;
                    } else {
                        self.c += qe;
                    }
                    self.states[cx].index = nmps;
                    self.renorm();
                } else {
                    self.c += qe;
                }
            } else {
                self.a -= qe;
                if self.a < qe {
                    self.c += qe;
                } else {
                    self.a = qe;
                }
                if switch {
                    self.states[cx].mps = 1 - s.mps;
                }
                self.states[cx].index = nlps;
                self.renorm();
            }
        }
        fn flush(mut self) -> Vec<u8> {
            let temp = self.c + self.a;
            self.c |= 0xFFFF;
            if self.c >= temp {
                self.c -= 0x8000;
            }
            self.c <<= self.ct;
            self.byte_out();
            self.c <<= self.ct;
            self.byte_out();
            let mut out = self.out;
            if out.last() == Some(&0xFF) {
                out.pop();
            }
            out.remove(0);
            out
        }
    }

    #[test]
    fn round_trips_random_decisions_in_every_context() {
        let mut seed = 0x1234_5678u32;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        for skew in [2u32, 8, 64] {
            let decisions: Vec<(usize, u8)> = (0..20_000)
                .map(|_| {
                    let r = next();
                    (
                        (r % CONTEXTS as u32) as usize,
                        u8::from((r >> 8) % skew == 0),
                    )
                })
                .collect();
            let mut enc = Encoder::new();
            for &(cx, d) in &decisions {
                enc.encode(cx, d);
            }
            let bytes = enc.flush();
            let mut dec = Mq::new(&bytes);
            for (i, &(cx, d)) in decisions.iter().enumerate() {
                assert_eq!(dec.decode(cx), d, "skew {skew}, decision {i}");
            }
        }
    }

    #[test]
    fn empty_segment_never_panics() {
        let mut dec = Mq::new(&[]);
        for i in 0..10_000 {
            dec.decode(i % CONTEXTS);
        }
    }
}
