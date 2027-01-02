//! Big-endian, MSB-first bit reader compatible with `it.unimi.dsi.io.InputBitStream`.

#[derive(Clone)]
pub struct BitReader<'a> {
    data: &'a [u8],
    /// Absolute bit position.
    pos: u64,
}

impl<'a> BitReader<'a> {
    #[inline]
    pub fn new(data: &'a [u8], bit_pos: u64) -> Self {
        Self { data, pos: bit_pos }
    }

    #[inline]
    pub fn position(&self) -> u64 {
        self.pos
    }

    /// Peek up to 64 bits starting at the current position without advancing.
    /// Bits beyond the end of the data are read as zeros.
    #[inline]
    fn peek64(&self) -> u64 {
        let byte = (self.pos >> 3) as usize;
        let shift = (self.pos & 7) as u32;
        let mut buf = [0u8; 16];
        let end = (byte + 9).min(self.data.len());
        if byte < self.data.len() {
            buf[..end - byte].copy_from_slice(&self.data[byte..end]);
        }
        let hi = u64::from_be_bytes(buf[0..8].try_into().unwrap());
        if shift == 0 {
            hi
        } else {
            let lo = buf[8] as u64;
            (hi << shift) | (lo >> (8 - shift))
        }
    }

    #[inline]
    pub fn read_bit(&mut self) -> u64 {
        let byte = (self.pos >> 3) as usize;
        let bit = if byte < self.data.len() {
            ((self.data[byte] >> (7 - (self.pos & 7))) & 1) as u64
        } else {
            0
        };
        self.pos += 1;
        bit
    }

    /// Read `n` (<= 64) bits as an unsigned integer.
    #[inline]
    pub fn read_int(&mut self, n: u32) -> u64 {
        if n == 0 {
            return 0;
        }
        let v = self.peek64() >> (64 - n);
        self.pos += n as u64;
        v
    }

    /// Unary code: number of zeros before the terminating one.
    #[inline]
    pub fn read_unary(&mut self) -> u64 {
        let mut count = 0u64;
        loop {
            let w = self.peek64();
            if w != 0 {
                let lz = w.leading_zeros() as u64;
                self.pos += lz + 1;
                return count + lz;
            }
            // 64 zero bits (or end of data)
            if (self.pos >> 3) as usize >= self.data.len() {
                // Out of data: treat as terminator to avoid infinite loop.
                self.pos += 1;
                return count;
            }
            count += 64;
            self.pos += 64;
        }
    }

    #[inline]
    pub fn read_gamma(&mut self) -> u64 {
        // A gamma code has k zeroes followed by the k+1 bits of value+1.
        // Decode both parts from one word when the entire code fits.
        let byte = (self.pos >> 3) as usize;
        if let Some(bytes) = self.data.get(byte..byte + 8) {
            let shift = (self.pos & 7) as u32;
            let word = u64::from_be_bytes(bytes.try_into().unwrap()) << shift;
            let width = 2 * word.leading_zeros() + 1;
            if width + shift <= 64 {
                self.pos += u64::from(width);
                return (word >> (64 - width)) - 1;
            }
        }

        let msb = self.read_unary() as u32;
        ((1u64 << msb) | self.read_int(msb)) - 1
    }

    #[inline]
    pub fn read_delta(&mut self) -> u64 {
        let msb = self.read_gamma() as u32;
        ((1u64 << msb) | self.read_int(msb)) - 1
    }

    #[inline]
    fn try_zeta3(&mut self) -> Option<u64> {
        let byte = (self.pos >> 3) as usize;
        let bytes = self.data.get(byte..byte + 8)?;
        let shift = (self.pos & 7) as u32;
        let word = u64::from_be_bytes(bytes.try_into().unwrap()) << shift;
        let h = word.leading_zeros();
        // The unary prefix takes h+1 bits. The payload uses 3h+2
        // bits or one more. Only commit once both forms fit.
        let width = 4 * (h + 1);
        if width + shift > 64 {
            return None;
        }
        let left = 1u64 << (3 * h);
        let payload = (word << (h + 1)) >> (64 - 3 * (h + 1));
        let short = payload >> 1;
        if short < left {
            self.pos += u64::from(width - 1);
            Some(short + left - 1)
        } else {
            self.pos += u64::from(width);
            Some(payload - 1)
        }
    }

    #[inline]
    pub fn read_zeta(&mut self, k: u32) -> u64 {
        if k == 3 {
            if let Some(value) = self.try_zeta3() {
                return value;
            }
        }
        let h = self.read_unary() as u32;
        let left = 1u64 << (h * k);
        let m = self.read_int(h * k + k - 1);
        if m < left {
            m + left - 1
        } else {
            (m << 1) + self.read_bit() - 1
        }
    }

    #[inline]
    pub fn read_zeta3(&mut self) -> u64 {
        self.read_zeta(3)
    }
}

/// Standard bijection from naturals to integers used by WebGraph.
#[inline]
pub fn nat2int(n: u64) -> i64 {
    if n & 1 == 0 {
        (n >> 1) as i64
    } else {
        -((n >> 1) as i64) - 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Minimal MSB-first bit writer to produce test vectors.
    struct W {
        bytes: Vec<u8>,
        nbits: usize,
    }
    impl W {
        fn new() -> Self {
            Self {
                bytes: vec![],
                nbits: 0,
            }
        }
        fn bit(&mut self, b: u64) {
            if self.nbits.is_multiple_of(8) {
                self.bytes.push(0);
            }
            if b != 0 {
                let i = self.nbits / 8;
                self.bytes[i] |= 1 << (7 - (self.nbits % 8));
            }
            self.nbits += 1;
        }
        fn int(&mut self, v: u64, n: u32) {
            for i in (0..n).rev() {
                self.bit((v >> i) & 1);
            }
        }
        fn unary(&mut self, x: u64) {
            for _ in 0..x {
                self.bit(0);
            }
            self.bit(1);
        }
        fn gamma(&mut self, x: u64) {
            let x1 = x + 1;
            let msb = 63 - x1.leading_zeros();
            self.unary(msb as u64);
            self.int(x1 & ((1 << msb) - 1), msb);
        }
        fn zeta(&mut self, x: u64, k: u32) {
            let x1 = x + 1;
            let msb = 63 - x1.leading_zeros();
            let h = msb / k;
            self.unary(h as u64);
            let left = 1u64 << (h * k);
            if x1 - left < left {
                self.int(x1 - left, h * k + k - 1);
            } else {
                self.int(x1, h * k + k);
            }
        }
    }

    #[test]
    fn zeta_three_preserves_both_payload_lengths_and_the_next_bit() {
        for alignment in 0..8 {
            for h in 0..21 {
                let left = 1u64 << (3 * h);
                for plus_one in [left, 2 * left - 1, 2 * left, 2 * left + 1, 8 * left - 1] {
                    let mut w = W::new();
                    w.int(0xff, alignment);
                    w.zeta(plus_one - 1, 3);
                    let end = w.nbits as u64;
                    w.int(0xface, 16);
                    w.int(0, 64);
                    let mut r = BitReader::new(&w.bytes, alignment as u64);
                    let mut short = r.clone();
                    if alignment + 4 * (h + 1) <= 64 {
                        assert_eq!(short.try_zeta3(), Some(plus_one - 1));
                        assert_eq!(short.position(), end);
                    } else {
                        assert_eq!(short.try_zeta3(), None);
                        assert_eq!(short.position(), alignment as u64);
                    }
                    assert_eq!(r.read_zeta(3), plus_one - 1);
                    assert_eq!(r.position(), end);
                    assert_eq!(r.read_int(16), 0xface);
                }
            }
        }
    }

    #[test]
    fn short_buffers_and_other_zeta_parameters_keep_the_original_cursor() {
        for k in 1..=6 {
            for alignment in 0..8 {
                for value in 0..128 {
                    let mut w = W::new();
                    w.int(0, alignment);
                    w.zeta(value, k);
                    let mut r = BitReader::new(&w.bytes, alignment as u64);
                    assert_eq!(r.try_zeta3(), None);
                    assert_eq!(r.position(), alignment as u64);
                    assert_eq!(r.read_zeta(k), value);
                    assert_eq!(r.position(), w.nbits as u64);
                }
            }
        }
    }

    #[test]
    fn gamma_preserves_value_and_next_position_for_every_prefix_and_alignment() {
        for alignment in 0..8 {
            for prefix in 0..64 {
                let leading = 1u64 << prefix;
                for tail in [0, (leading - 1) & 0xaaaa_aaaa_aaaa_aaaa, leading - 1] {
                    let expected = (leading | tail) - 1;
                    let mut w = W::new();
                    w.int(0xff, alignment);
                    w.gamma(expected);
                    let next = w.nbits as u64;
                    w.int(0xb5, 8);
                    w.int(u64::MAX, 64);
                    let mut r = BitReader::new(&w.bytes, u64::from(alignment));
                    assert_eq!(r.read_gamma(), expected);
                    assert_eq!(r.position(), next);
                    assert_eq!(r.read_int(8), 0xb5);
                }
            }
        }
    }

    #[test]
    fn gamma_at_end_preserves_unary_and_zero_padded_payload() {
        for byte in 1..=255u8 {
            for start in 0..=9 {
                let bytes = [byte];
                if start < 8 && byte << start == 0 {
                    // An unterminated unary run can exceed the integer width.
                    continue;
                }
                let mut reference = BitReader::new(&bytes, start);
                let prefix = reference.read_unary() as u32;
                let value = ((1u64 << prefix) | reference.read_int(prefix)) - 1;
                let mut actual = BitReader::new(&bytes, start);
                assert_eq!(actual.read_gamma(), value);
                assert_eq!(actual.position(), reference.position());
            }
        }
    }

    #[test]
    fn roundtrip_codes() {
        let vals = [
            0u64,
            1,
            2,
            3,
            7,
            8,
            100,
            1000,
            65535,
            1 << 20,
            (1 << 33) + 5,
        ];
        let mut w = W::new();
        for &v in &vals {
            w.gamma(v);
            w.zeta(v, 3);
            w.unary(v % 70);
            w.int(v, 40);
        }
        let mut r = BitReader::new(&w.bytes, 0);
        for &v in &vals {
            assert_eq!(r.read_gamma(), v);
            assert_eq!(r.read_zeta3(), v);
            assert_eq!(r.read_unary(), v % 70);
            assert_eq!(r.read_int(40), v);
        }
    }

    #[test]
    fn nat2int_bijection() {
        assert_eq!(nat2int(0), 0);
        assert_eq!(nat2int(1), -1);
        assert_eq!(nat2int(2), 1);
        assert_eq!(nat2int(3), -2);
    }
}
