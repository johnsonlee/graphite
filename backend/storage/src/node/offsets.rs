//! Recover the optional ID/offset cache by parsing the original frames. Both
//! ordinary historical loads and portable fact validation use the same boundaries.
use super::Node;
use crate::facts::{FactControl, FactError};
use crate::{io::MAGIC_NODEOFFSETS, Bytes};
use std::io::{self, ErrorKind};

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, message.into())
}

pub(crate) fn recover(
    data: &[u8],
    version: u8,
    capacity: usize,
    control: &dyn FactControl,
    mut on_frame: impl FnMut(usize, u8) -> Result<(), FactError>,
) -> Result<Bytes, FactError> {
    let raw = data
        .get(4..8)
        .ok_or_else(|| invalid("truncated node header"))?;
    let count = usize::try_from(i32::from_be_bytes(raw.try_into().unwrap()))
        .map_err(|_| invalid("negative node count"))?;
    if count > capacity || count > (data.len() - 8) / 5 {
        return Err(invalid("invalid historical node count").into());
    }
    let slots = i32::try_from(capacity).map_err(|_| invalid("invalid historical node capacity"))?;
    let length = capacity
        .checked_mul(8)
        .and_then(|v| v.checked_add(8))
        .ok_or_else(|| invalid("historical node capacity overflow"))?;
    // Sparsely backed slots preserve legacy IDs without per-hole heap allocations
    // or filling/replacing anything in the source directory or archive.
    let file = tempfile::tempfile()?;
    file.set_len(length as u64)?;
    // SAFETY: the anonymous file has no other writers or mappings.
    let mut offsets = unsafe { memmap2::MmapMut::map_mut(&file)? };
    offsets[..4].copy_from_slice(&(MAGIC_NODEOFFSETS | i32::from(version)).to_be_bytes());
    offsets[4..8].copy_from_slice(&slots.to_be_bytes());
    let mut pos = 8;
    for _ in 0..count {
        let remaining = &data[pos..];
        let len = Node::frame_prefix_len(remaining, version, control).map_err(|e| match e {
            super::NodeDecodeError::Interrupted => FactError::Interrupted,
            _ => FactError::Io(invalid(format!(
                "invalid historical node at byte {pos}: {e}"
            ))),
        })?;
        let id = u32::from_be_bytes(remaining[..4].try_into().unwrap()) as usize;
        if id >= capacity {
            return Err(
                invalid(format!("historical node {id} outside capacity {capacity}")).into(),
            );
        }
        let slot = &mut offsets[8 + id * 8..16 + id * 8];
        if slot != [0; 8] {
            return Err(invalid(format!("duplicate historical node ID {id}")).into());
        }
        slot.copy_from_slice(&(pos as u64 + 1).to_be_bytes());
        control.checkpoint(1, len as u64)?;
        on_frame(pos, remaining[4])?;
        pos += len;
    }
    if pos != data.len() {
        return Err(invalid("trailing historical node data").into());
    }
    Ok(Bytes::whole(offsets.make_read_only()?))
}
