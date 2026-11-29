//! Sequential BVGraph decoding for explicit fact validation. Offsets are a rebuildable cache.
use super::super::{FactControl, FactError};
use crate::bvgraph::{BvProperties, Code};
use std::collections::VecDeque;

fn invalid(reason: &str) -> FactError {
    FactError::Integrity(format!("invalid forward.graph: {reason}"))
}

struct Bits<'a> {
    bytes: &'a [u8],
    control: &'a dyn FactControl,
    polled: usize,
    pos: usize,
}
impl Bits<'_> {
    fn int(&mut self, n: u32) -> Result<u64, FactError> {
        if self.pos - self.polled >= 8192 {
            self.control
                .checkpoint(1, ((self.pos - self.polled) / 8) as u64)?;
            self.polled = self.pos;
        }
        if n > 63 || (self.pos as u128 + u128::from(n)) > self.bytes.len() as u128 * 8 {
            return Err(invalid("truncated or overflowing bit code"));
        }
        let mut left = n;
        let mut value = 0;
        while left != 0 {
            let avail = 8 - (self.pos % 8) as u32;
            let take = left.min(avail);
            let mask = (1u64 << take) - 1;
            value =
                (value << take) | (u64::from(self.bytes[self.pos / 8]) >> (avail - take) & mask);
            self.pos += take as usize;
            left -= take;
        }
        Ok(value)
    }
    fn unary(&mut self) -> Result<u64, FactError> {
        let start = self.pos;
        while self.int(1)? == 0 {}
        Ok((self.pos - start - 1) as u64)
    }
    fn code(&mut self, code: Code) -> Result<u64, FactError> {
        let overflow = || invalid("integer code overflow");
        let prefix = |v: u64| {
            u32::try_from(v)
                .ok()
                .filter(|&s| s < 63)
                .ok_or_else(overflow)
        };
        Ok(match code {
            Code::Unary => self.unary()?,
            Code::Gamma | Code::Delta => {
                let shift = prefix(match code {
                    Code::Gamma => self.unary()?,
                    _ => self.code(Code::Gamma)?,
                })?;
                ((1 << shift) | self.int(shift)?) - 1
            }
            Code::Zeta(k) => {
                let h = prefix(self.unary()?)?;
                let shift = h.checked_mul(k).filter(|&n| n < 63).ok_or_else(overflow)?;
                let width = shift
                    .checked_add(k)
                    .filter(|&n| (1..=63).contains(&n))
                    .ok_or_else(overflow)?;
                let left = 1 << shift;
                let m = self.int(width - 1)?;
                if m < left {
                    m + left - 1
                } else {
                    (m << 1) + self.int(1)? - 1
                }
            }
            Code::Nibble => {
                let mut n = 0u64;
                loop {
                    let last = self.int(1)? != 0;
                    let v = self.int(3)?;
                    n = n
                        .checked_mul(8)
                        .and_then(|n| n.checked_add(v))
                        .ok_or_else(overflow)?;
                    if last {
                        break n;
                    }
                }
            }
        })
    }
    fn size(&mut self, c: Code) -> Result<usize, FactError> {
        usize::try_from(self.code(c)?).map_err(|_| invalid("count overflow"))
    }
    fn target(&mut self, from: u32, c: Code, limit: usize) -> Result<u32, FactError> {
        let n = self.code(c)?;
        let target = i128::from(from) + i128::from(crate::bits::nat2int(n));
        if !(0..limit as i128).contains(&target) {
            return Err(invalid("target outside node domain"));
        }
        Ok(target as u32)
    }
    fn row(
        &mut self,
        p: &BvProperties,
        from: u32,
        degree: usize,
        hist: &VecDeque<Vec<u32>>,
    ) -> Result<Vec<u32>, FactError> {
        let mut row = Vec::new();
        if degree == 0 {
            return Ok(row);
        }
        if p.window_size != 0 {
            let distance = self.size(p.reference_code)?;
            if distance != 0 {
                let previous = hist
                    .get(
                        hist.len()
                            .checked_sub(distance)
                            .ok_or_else(|| invalid("reference outside preceding window"))?,
                    )
                    .ok_or_else(|| invalid("missing referenced row"))?;
                let blocks = self.size(p.block_count_code)?;
                if blocks.saturating_sub(1) > previous.len() {
                    return Err(invalid("reference block count exceeds row"));
                }
                let mut start = 0usize;
                for i in 0..blocks {
                    let n = self
                        .size(p.block_code)?
                        .checked_add(usize::from(i > 0))
                        .ok_or_else(|| invalid("reference block overflow"))?;
                    let end = start
                        .checked_add(n)
                        .filter(|&e| e <= previous.len())
                        .ok_or_else(|| invalid("reference block exceeds row"))?;
                    if i % 2 == 0 {
                        if n > degree - row.len() {
                            return Err(invalid("copy exceeds degree"));
                        }
                        for chunk in previous[start..end].chunks(1024) {
                            self.control.checkpoint(chunk.len() as u64, 0)?;
                            row.extend_from_slice(chunk);
                        }
                    }
                    start = end;
                }
                if blocks % 2 == 0 {
                    if previous.len() - start > degree - row.len() {
                        return Err(invalid("remainder exceeds degree"));
                    }
                    for chunk in previous[start..].chunks(1024) {
                        self.control.checkpoint(chunk.len() as u64, 0)?;
                        row.extend_from_slice(chunk);
                    }
                }
            }
        }
        let copied = row.len();
        if p.min_interval_length != 0 && row.len() < degree {
            let count = self.size(p.interval_code)?;
            if count > (degree - row.len()) / p.min_interval_length {
                return Err(invalid("interval count exceeds degree"));
            }
            let mut end = 0usize;
            for i in 0..count {
                let start = if i == 0 {
                    self.target(from, p.interval_code, p.nodes)? as usize
                } else {
                    self.size(p.interval_code)?
                        .checked_add(1)
                        .and_then(|gap| end.checked_add(gap))
                        .ok_or_else(|| invalid("interval start overflow"))?
                };
                let len = self
                    .size(p.interval_code)?
                    .checked_add(p.min_interval_length)
                    .filter(|&n| n <= degree - row.len())
                    .ok_or_else(|| invalid("interval length exceeds degree"))?;
                end = start
                    .checked_add(len)
                    .filter(|&e| e <= p.nodes)
                    .ok_or_else(|| invalid("interval outside node domain"))?;
                for from in (start..end).step_by(1024) {
                    let until = end.min(from + 1024);
                    self.control.checkpoint((until - from) as u64, 0)?;
                    row.extend((from..until).map(|id| id as u32));
                }
            }
        }
        let intervals = row.len();
        if row.len() < degree {
            let mut id = self.target(from, p.residual_code, p.nodes)?;
            row.push(id);
            while row.len() < degree {
                id = self
                    .code(p.residual_code)?
                    .checked_add(1)
                    .and_then(|gap| u64::from(id).checked_add(gap))
                    .filter(|&id| id < p.nodes as u64)
                    .ok_or_else(|| invalid("residual outside node domain"))?
                    as u32;
                row.push(id);
            }
        }
        // Each of the three BVGraph sections is already sorted. A bounded merge
        // preserves equal physical targets without an uncancellable whole-row sort.
        if copied == degree || (copied == 0 && (intervals == 0 || intervals == degree)) {
            return Ok(row);
        }
        let mut parts = [&row[..copied], &row[copied..intervals], &row[intervals..]];
        let mut output = Vec::with_capacity(degree);
        for i in 0..degree {
            if i % 1024 == 0 {
                self.control.checkpoint((degree - i).min(1024) as u64, 0)?;
            }
            let (part, &target) = parts
                .iter()
                .enumerate()
                .filter_map(|(i, p)| p.first().map(|v| (i, v)))
                .min_by_key(|(_, target)| *target)
                .expect("validated row length");
            parts[part] = &parts[part][1..];
            output.push(target);
        }
        Ok(output)
    }
}

pub(super) fn walk(
    data: &[u8],
    p: &BvProperties,
    control: &dyn FactControl,
    mut visit: impl FnMut(u32, u32, u64) -> Result<(), FactError>,
) -> Result<(), FactError> {
    let mut r = Bits {
        bytes: data,
        control,
        polled: 0,
        pos: 0,
    };
    if p.nodes as u128 > data.len() as u128 * 8 {
        return Err(invalid("node count exceeds bitstream"));
    }
    let mut history = VecDeque::new();
    let mut arcs = 0u64;
    for from in 0..p.nodes {
        control.checkpoint(1, 0)?;
        let degree = r.size(p.outdegree_code)?;
        if degree as u64 > p.arcs - arcs {
            return Err(invalid("degree exceeds remaining declared arcs"));
        }
        let row = r.row(p, from as u32, degree, &history)?;
        for &to in &row {
            visit(from as u32, to, arcs)?;
            arcs += 1;
        }
        if p.window_size != 0 {
            if history.len() == p.window_size {
                history.pop_front();
            }
            history.push_back(row);
        }
    }
    control.checkpoint(0, (r.pos - r.polled).div_ceil(8) as u64)?;
    if arcs != p.arcs {
        return Err(invalid("arc count differs from properties"));
    }
    let padding = data
        .len()
        .checked_mul(8)
        .and_then(|n| n.checked_sub(r.pos))
        .ok_or_else(|| invalid("bit length overflow"))?;
    // The interchange writer reserves one zero byte for an otherwise empty mmap.
    if padding > if p.nodes == 0 { 8 } else { 7 } || r.int(padding as u32)? != 0 {
        return Err(invalid("trailing data"));
    }
    Ok(())
}
