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
    on_frame: impl FnMut(usize, u8) -> Result<(), FactError>,
) -> Result<Bytes, FactError> {
    recover_with_policy(data, version, capacity, control, on_frame, false)
}

pub(crate) fn recover_legacy(
    data: &[u8],
    version: u8,
    capacity: usize,
    control: &dyn FactControl,
    on_frame: impl FnMut(usize, u8) -> Result<(), FactError>,
) -> Result<Bytes, FactError> {
    recover_with_policy(data, version, capacity, control, on_frame, true)
}

fn recover_with_policy(
    data: &[u8],
    version: u8,
    capacity: usize,
    control: &dyn FactControl,
    mut on_frame: impl FnMut(usize, u8) -> Result<(), FactError>,
    legacy: bool,
) -> Result<Bytes, FactError> {
    control.checkpoint(0, 0)?;
    let raw = data
        .get(4..8)
        .ok_or_else(|| invalid("truncated node header"))?;
    let count = usize::try_from(i32::from_be_bytes(raw.try_into().unwrap()))
        .map_err(|_| invalid("negative node count"))?;
    if (!legacy && count > capacity) || count > (data.len() - 8) / 5 {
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
        let prefix = if legacy {
            Node::legacy_frame_prefix_len(remaining, version, control)
        } else {
            Node::frame_prefix_len(remaining, version, control)
        };
        let len = prefix.map_err(|e| match e {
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
        if !legacy && slot != [0; 8] {
            return Err(invalid(format!("duplicate historical node ID {id}")).into());
        }
        // The stream is an occurrence inventory; the lookup selects the latest
        // occurrence even when its kind differs from an earlier one.
        slot.copy_from_slice(&(pos as u64 + 1).to_be_bytes());
        control.checkpoint(1, len as u64)?;
        on_frame(pos, remaining[4])?;
        pos += len;
    }
    if pos != data.len() {
        return Err(invalid("trailing historical node data").into());
    }
    control.checkpoint(0, 0)?;
    Ok(Bytes::whole(offsets.make_read_only()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::node::{NodeKind, TAG_ENUM_CONSTANT, TAG_INT_CONSTANT, TAG_STRING_CONSTANT};

    fn record(id: u32, tag: u8, words: &[i32]) -> Vec<u8> {
        let mut bytes = id.to_be_bytes().to_vec();
        bytes.push(tag);
        for word in words {
            bytes.extend(word.to_be_bytes());
        }
        bytes
    }
    fn stream(records: &[Vec<u8>]) -> Vec<u8> {
        let mut bytes = (crate::io::MAGIC_NODEDATA | 3).to_be_bytes().to_vec();
        bytes.extend((records.len() as i32).to_be_bytes());
        for record in records {
            bytes.extend(record);
        }
        bytes
    }
    fn offset(bytes: &[u8], id: usize) -> usize {
        u64::from_be_bytes(bytes[8 + id * 8..16 + id * 8].try_into().unwrap()) as usize - 1
    }

    #[test]
    fn legacy_recovery_keeps_occurrences_and_latest_cross_type_lookup() {
        let data = stream(&[
            record(0, TAG_INT_CONSTANT, &[10]),
            record(0, TAG_INT_CONSTANT, &[20]),
            record(0, TAG_STRING_CONSTANT, &[0]),
        ]);
        let mut occurrences = Vec::new();
        let offsets = recover_legacy(&data, 3, 1, &(), |pos, tag| {
            occurrences.push((pos, tag));
            Ok(())
        })
        .unwrap();
        assert_eq!(
            occurrences,
            vec![
                (8, TAG_INT_CONSTANT),
                (17, TAG_INT_CONSTANT),
                (26, TAG_STRING_CONSTANT)
            ]
        );
        assert_eq!(offset(&offsets, 0), 26);
        assert!(matches!(
            Node::read(&data, offset(&offsets, 0), 3).unwrap().kind,
            NodeKind::StringConstant(0)
        ));
        assert!(recover(&data, 3, 1, &(), |_, _| Ok(())).is_err());
    }

    #[test]
    fn legacy_recovery_retains_negative_lists_and_unknown_literal_string_fallback() {
        let negative = record(0, TAG_ENUM_CONSTANT, &[0, 0, -7]);
        let mut fallback = record(1, TAG_ENUM_CONSTANT, &[0, 0, 1]);
        fallback.push(255);
        fallback.extend(0u32.to_be_bytes());
        let data = stream(&[negative.clone(), fallback]);
        let offsets = recover_legacy(&data, 3, 2, &(), |_, _| Ok(())).unwrap();
        assert_eq!(offset(&offsets, 1), 8 + negative.len());
        assert!(
            matches!(Node::read(&data, offset(&offsets, 0), 3).unwrap().kind, NodeKind::EnumConstant { args, .. } if args.is_empty())
        );
        assert!(
            matches!(Node::read(&data, offset(&offsets, 1), 3).unwrap().kind, NodeKind::EnumConstant { args, .. } if matches!(args.as_slice(), [crate::AnyValue::Str(0)]))
        );
        assert!(recover(&data, 3, 2, &(), |_, _| Ok(())).is_err());
    }

    #[test]
    fn legacy_recovery_rejects_corrupt_latest_record_and_never_publishes_after_control_failure() {
        let mut malformed = record(0, TAG_INT_CONSTANT, &[2]);
        malformed.pop();
        let bad = stream(&[record(0, TAG_INT_CONSTANT, &[1]), malformed]);
        assert!(recover_legacy(&bad, 3, 1, &(), |_, _| Ok(())).is_err());
        let data = stream(&[
            record(0, TAG_INT_CONSTANT, &[1]),
            record(0, TAG_INT_CONSTANT, &[2]),
        ]);
        let visited = std::cell::Cell::new(0);
        let control = |_: u64, _: u64| {
            if visited.get() == 2 {
                Err(FactError::Interrupted)
            } else {
                Ok(())
            }
        };
        let result = recover_legacy(&data, 3, 1, &control, |_, _| {
            visited.set(visited.get() + 1);
            Ok(())
        });
        assert!(matches!(result, Err(FactError::Interrupted)));
        assert_eq!(visited.get(), 2);
        let retried = recover_legacy(&data, 3, 1, &(), |_, _| Ok(())).unwrap();
        assert_eq!(offset(&retried, 0), 17);
    }

    #[test]
    fn load_without_optional_offsets_recovers_repeated_cross_type_ids() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graph");
        crate::interchange::import_json(&br#"{"version":1,"methods":[],"nodes":[{"id":0,"kind":"StringConstant","value":"retained"}],"edges":[]}"#[..], &path).unwrap();
        let data = stream(&[
            record(0, TAG_INT_CONSTANT, &[10]),
            record(0, TAG_STRING_CONSTANT, &[0]),
        ]);
        std::fs::write(path.join("graph.nodedata"), data).unwrap();
        std::fs::remove_file(path.join("graph.nodeoffsets")).unwrap();
        assert!(crate::Graph::load(&path).is_err());
        std::fs::remove_file(path.join("graph.manifest")).unwrap();
        let graph = crate::Graph::load(&path).unwrap();
        assert_eq!(graph.node_offset(0), Some(17));
        assert!(matches!(
            graph.node(0).unwrap().kind,
            NodeKind::StringConstant(0)
        ));
        assert!(!path.join("graph.nodeoffsets").exists());
    }
}
