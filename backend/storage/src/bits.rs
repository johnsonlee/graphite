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
        let tail = self.data.get(byte..).unwrap_or_default();
        let (word, next) = if let Some(bytes) = tail.first_chunk::<9>() {
            (
                u64::from_be_bytes(bytes[..8].try_into().unwrap()),
                u64::from(bytes[8]),
            )
        } else {
            let mut padded = [0; 8];
            padded[..tail.len()].copy_from_slice(tail);
            (u64::from_be_bytes(padded), 0)
        };
        (word << shift) | (next >> (8 - shift))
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
        // A leading one is the entire code for zero. Legacy sparse graphs can
        // contain long runs of zero outdegrees; these do not need a word peek.
        if self
            .data
            .get((self.pos >> 3) as usize)
            .is_some_and(|byte| byte & (0x80 >> (self.pos & 7)) != 0)
        {
            self.pos += 1;
            return 0;
        }
        let word = self.peek64();
        let leading = word.leading_zeros();
        if leading <= 31 {
            // The unary prefix and payload both fit in the word. After
            // shifting, the terminator is the leading bit of value + 1.
            let width = 2 * leading + 1;
            self.pos += u64::from(width);
            return (word >> (64 - width)) - 1;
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
    pub fn read_zeta(&mut self, k: u32) -> u64 {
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
        let word = self.peek64();
        let prefix_zeros = word.leading_zeros();
        // The unary prefix, payload and optional final bit use at most
        // 4 * prefix_zeros + 4 bits. Read them from the same window.
        if prefix_zeros >= 16 {
            return self.read_zeta(3);
        }
        let payload = word << (prefix_zeros + 1);
        let exponent = 3 * prefix_zeros;
        let width = exponent + 2;
        let m = payload >> (64 - width);
        self.pos += u64::from(prefix_zeros + 1 + width);
        let left = 1u64 << exponent;
        if m < left {
            m + left - 1
        } else {
            let last = (payload >> (63 - width)) & 1;
            self.pos += 1;
            (m << 1) + last - 1
        }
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
    fn word_peek_matches_individual_bits_across_full_and_padded_windows() {
        let data = [
            0x81, 0x7e, 0x33, 0xa1, 0x80, 0x91, 0x55, 0x7c, 0x2b, 0xe1, 0x24, 0x43,
        ];
        for end in 0..=data.len() {
            for at in 0..=(end + 1) * 8 {
                let mut actual = BitReader::new(&data[..end], at as u64);
                let mut expected = actual.clone();
                let bits = (0..64).fold(0, |value, _| (value << 1) | expected.read_bit());
                assert_eq!(actual.read_int(64), bits, "end={end}, position={at}");
                assert_eq!(actual.position(), expected.position());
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
    fn gamma_zero_consumes_exactly_one_bit_at_every_alignment() {
        for start in 0..8 {
            let mut encoded = W::new();
            for _ in 0..start {
                encoded.bit(0);
            }
            encoded.gamma(0);
            encoded.gamma(3);
            let mut reader = BitReader::new(&encoded.bytes, start);
            assert_eq!(reader.read_gamma(), 0);
            assert_eq!(reader.position(), start + 1);
            assert_eq!(reader.read_gamma(), 3);
            assert_eq!(reader.position(), encoded.nbits as u64);
        }
    }

    #[test]
    fn gamma_word_and_fallback_use_the_same_boundaries() {
        let mut empty = BitReader::new(&[], 0);
        assert_eq!(empty.read_gamma(), 0);
        assert_eq!(empty.position(), 1);

        for start in 0..8 {
            for leading in [1, 2, 7, 23, 30, 31, 32, 33, 62, 63] {
                let value = ((1u64 << leading) | (1 << (leading - 1))) - 1;
                let mut encoded = W::new();
                encoded.int(0, start);
                encoded.gamma(value);
                let end = encoded.nbits as u64;
                encoded.gamma(5);
                let mut reader = BitReader::new(&encoded.bytes, start.into());
                assert_eq!(reader.read_gamma(), value);
                assert_eq!(reader.position(), end);
                assert_eq!(reader.read_gamma(), 5);

                // Preserve the zero-padded payload of a truncated final code.
                let prefix_bytes = (start + leading + 1).div_ceil(8) as usize;
                let truncated = &encoded.bytes[..prefix_bytes];
                let mut legacy = BitReader::new(truncated, start.into());
                let length = legacy.read_unary() as u32;
                let expected = ((1u64 << length) | legacy.read_int(length)) - 1;
                let mut reader = BitReader::new(truncated, start.into());
                assert_eq!(reader.read_gamma(), expected);
                assert_eq!(reader.position(), legacy.position());
            }
        }
    }

    #[test]
    fn zeta3_window_matches_generic_decoder_at_width_and_eof_boundaries() {
        let mut empty = BitReader::new(&[], 0);
        assert_eq!(empty.read_zeta3(), 0);
        assert_eq!(empty.position(), 3);

        for start in 0u32..8 {
            for prefix_zeros in [0u32, 1, 7, 14, 15, 16, 20] {
                let left = 1u64 << (3 * prefix_zeros);
                for value in [left - 1, 2 * left - 2, 2 * left - 1, 8 * left - 2] {
                    let mut encoded = W::new();
                    encoded.int(0, start);
                    encoded.zeta(value, 3);
                    let end = encoded.nbits as u64;
                    encoded.zeta(5, 3);

                    let mut specialized = BitReader::new(&encoded.bytes, u64::from(start));
                    assert_eq!(specialized.read_zeta3(), value);
                    assert_eq!(specialized.position(), end);
                    assert_eq!(specialized.read_zeta3(), 5);

                    let prefix_bytes = (start + prefix_zeros + 1).div_ceil(8) as usize;
                    let truncated = &encoded.bytes[..prefix_bytes];
                    let mut generic = BitReader::new(truncated, u64::from(start));
                    let mut specialized = generic.clone();
                    assert_eq!(specialized.read_zeta3(), generic.read_zeta(3));
                    assert_eq!(specialized.position(), generic.position());
                }
            }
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
