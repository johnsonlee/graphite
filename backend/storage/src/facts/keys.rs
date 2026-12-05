//! Exact, disk-backed scoped record and semantic keys. The slot table stores
//! offsets; equal hashes compare the complete key bytes. No record collection
//! or all-keys memory allocation is needed for forward-reference validation.
use super::{FactControl, FactError};
use std::collections::hash_map::RandomState;
use std::fs::File;
use std::hash::BuildHasher;
use std::io::{Read, Seek, SeekFrom, Write};

pub(super) struct Keys<'a> {
    control: &'a dyn FactControl,
    slots: File,
    keys: File,
    mask: u64,
    hash: RandomState,
    populated: u64,
}

impl<'a> Keys<'a> {
    pub fn new(records: u64, control: &'a dyn FactControl) -> Result<Self, FactError> {
        // A forged count plus a sparse input file cannot reserve an enormous
        // temporary index. Grow it only as actual record identities arrive.
        let capacity = (records.min(4096) * 4).max(2).next_power_of_two();
        let slots = tempfile::tempfile()?;
        slots.set_len(
            capacity
                .checked_mul(8)
                .ok_or_else(|| FactError::Invalid("key index exceeds file offsets".into()))?,
        )?;
        Ok(Self {
            control,
            slots,
            keys: tempfile::tempfile()?,
            mask: capacity - 1,
            hash: RandomState::new(),
            populated: 0,
        })
    }
    pub fn insert(&mut self, key: &[u8]) -> Result<(), FactError> {
        if self.populated > self.mask / 2 {
            self.grow()?;
        }
        let (slot, found) = self.find(key)?;
        if found {
            return Err(FactError::Invalid(
                "duplicate record ID or semantic identity in family".into(),
            ));
        }
        let end = self.keys.seek(SeekFrom::End(0))?;
        let length = u32::try_from(key.len())
            .map_err(|_| FactError::Invalid("identity key too large".into()))?;
        self.keys.write_all(&length.to_be_bytes())?;
        for chunk in key.chunks(65536) {
            self.control.checkpoint(1, chunk.len() as u64)?;
            self.keys.write_all(chunk)?;
        }
        self.slots.seek(SeekFrom::Start(slot * 8))?;
        self.slots.write_all(&(end + 1).to_be_bytes())?;
        self.populated += 1;
        Ok(())
    }

    fn grow(&mut self) -> Result<(), FactError> {
        let capacity = (self.mask + 1)
            .checked_mul(2)
            .ok_or_else(|| FactError::Invalid("identity index exceeds supported size".into()))?;
        let slots = tempfile::tempfile()?;
        slots.set_len(
            capacity
                .checked_mul(8)
                .ok_or_else(|| FactError::Invalid("identity index exceeds file offsets".into()))?,
        )?;
        self.mask = capacity - 1;
        self.slots = slots;
        let mut key = Vec::new();
        let mut pos = 0;
        for _ in 0..self.populated {
            self.keys.seek(SeekFrom::Start(pos))?;
            let mut length = [0; 4];
            self.keys.read_exact(&mut length)?;
            let length = u32::from_be_bytes(length) as usize;
            key.resize(length, 0);
            for chunk in key.chunks_mut(65536) {
                self.control.checkpoint(1, chunk.len() as u64)?;
                self.keys.read_exact(chunk)?;
            }
            let (slot, found) = self.find(&key)?;
            if found {
                return Err(FactError::Integrity(
                    "duplicate key in temporary index".into(),
                ));
            }
            self.slots.seek(SeekFrom::Start(slot * 8))?;
            self.slots.write_all(&(pos + 1).to_be_bytes())?;
            pos += 4 + length as u64;
        }
        Ok(())
    }

    pub fn contains(&mut self, key: &[u8]) -> Result<bool, FactError> {
        Ok(self.find(key)?.1)
    }
    fn find(&mut self, key: &[u8]) -> Result<(u64, bool), FactError> {
        let mut slot = self.hash.hash_one(key) & self.mask;
        let mut buf = [0; 8192];
        for _ in 0..=self.mask {
            self.control.checkpoint(1, 8)?;
            self.slots.seek(SeekFrom::Start(slot * 8))?;
            self.slots.read_exact(&mut buf[..8])?;
            let ptr = u64::from_be_bytes(buf[..8].try_into().unwrap());
            if ptr == 0 {
                return Ok((slot, false));
            }
            self.keys.seek(SeekFrom::Start(ptr - 1))?;
            self.keys.read_exact(&mut buf[..4])?;
            if u32::from_be_bytes(buf[..4].try_into().unwrap()) as usize == key.len() {
                let mut matches = true;
                for chunk in key.chunks(buf.len()) {
                    self.control.checkpoint(1, chunk.len() as u64)?;
                    self.keys.read_exact(&mut buf[..chunk.len()])?;
                    if chunk != &buf[..chunk.len()] {
                        matches = false;
                        break;
                    }
                }
                if matches {
                    return Ok((slot, true));
                }
            }
            slot = (slot + 1) & self.mask;
        }
        Err(FactError::Integrity(
            "temporary identity index is full".into(),
        ))
    }
}
