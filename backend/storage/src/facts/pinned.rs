//! Read through the original handle after an archive or directory is replaced.
use super::{FactControl, FactError};
use crate::{Bytes, GraphSource};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{self, BufReader, Read, Write};

pub(super) enum Pinned {
    File(std::sync::Arc<File>),
    Archive(Bytes),
    Range {
        file: std::sync::Arc<File>,
        offset: u64,
        length: u64,
    },
}

impl Pinned {
    pub fn open(src: &GraphSource, name: &str) -> Result<Option<Self>, FactError> {
        match src {
            GraphSource::CapturedDirectory(d) => Ok(d.fact_entry(name)?.map(|entry| match entry {
                crate::source::Backing::Mapped(bytes)
                | crate::source::Backing::MappedFile { bytes, .. } => Self::Archive(bytes.clone()),
                crate::source::Backing::File(file) => Self::File(file.clone()),
            })),
            GraphSource::Container(c) => {
                if name == super::SEAL_NAME {
                    if let Some(bytes) = c.fact_seal() {
                        return Ok(Some(Self::Archive(bytes)));
                    }
                }
                Ok(c.range(name).map(|(file, offset, length)| Self::Range {
                    file,
                    offset,
                    length,
                }))
            }
            GraphSource::Dir(dir) => {
                let path = dir.join(name);
                let metadata = match std::fs::symlink_metadata(&path) {
                    Ok(m) => m,
                    Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
                    Err(e) => return Err(e.into()),
                };
                if !metadata.is_file() {
                    return Err(FactError::Integrity(format!(
                        "not a regular file: {}",
                        path.display()
                    )));
                }
                Ok(Some(Self::File(std::sync::Arc::new(File::open(path)?))))
            }
        }
    }
    pub fn len(&self) -> io::Result<u64> {
        match self {
            Self::File(f) => Ok(f.metadata()?.len()),
            Self::Archive(b) => Ok(b.len() as u64),
            Self::Range { length, .. } => Ok(*length),
        }
    }
    pub fn read_at(&self, out: &mut [u8], pos: u64) -> io::Result<usize> {
        match self {
            Self::File(f) => crate::source::file_read_at(f, out, pos),
            Self::Range {
                file,
                offset,
                length,
            } => {
                let n = length.saturating_sub(pos).min(out.len() as u64) as usize;
                if n == 0 {
                    return Ok(0);
                }
                let read = crate::source::file_read_at(file, &mut out[..n], offset + pos)?;
                if read == 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "archive entry truncated after opening",
                    ));
                }
                Ok(read)
            }
            Self::Archive(b) => {
                let slice = usize::try_from(pos)
                    .ok()
                    .and_then(|p| b.get(p..))
                    .unwrap_or_default();
                let mut available = slice;
                available.read(out)
            }
        }
    }
    pub fn reader(&self) -> BufReader<impl Read + '_> {
        BufReader::with_capacity(
            64 * 1024,
            Reader {
                source: self,
                pos: 0,
            },
        )
    }
    pub fn small(&self, limit: usize, control: &dyn FactControl) -> Result<Vec<u8>, FactError> {
        if self.len()? > limit as u64 {
            return Err(FactError::Integrity(
                "entry exceeds its length limit".into(),
            ));
        }
        let mut buf = Vec::new();
        let mut reader = self.reader().take(limit as u64 + 1);
        let mut scratch = [0; 65536];
        loop {
            control.checkpoint(0, 0)?;
            let n = reader.read(&mut scratch)?;
            if n == 0 {
                break;
            }
            control.checkpoint(1, n as u64)?;
            buf.extend_from_slice(&scratch[..n]);
        }
        if buf.len() > limit {
            return Err(FactError::Integrity(
                "entry grew beyond its length limit".into(),
            ));
        }
        Ok(buf)
    }
    pub fn digest(&self, control: &dyn FactControl) -> Result<(u64, [u8; 32]), FactError> {
        let mut hash = Sha256::new();
        let mut input = self.reader();
        let mut len = 0u64;
        let mut buf = [0; 65536];
        loop {
            control.checkpoint(0, 0)?;
            let n = input.read(&mut buf)?;
            if n == 0 {
                break;
            }
            control.checkpoint(1, n as u64)?;
            hash.update(&buf[..n]);
            len += n as u64;
        }
        Ok((len, hash.finalize().into()))
    }
    /// Directory files can also be overwritten in place. Make a private copy
    /// only for random-access verification of legacy references; the digest
    /// proves every byte of the copy against the selected node generation.
    pub fn verified_copy(
        &self,
        expected: &[u8; 32],
        control: &dyn FactControl,
    ) -> Result<Bytes, FactError> {
        // An archive mapping can observe in-place writes just like a directory file.
        // Build the immutable random-access view from the same bytes we hash.
        let mut file = tempfile::tempfile()?;
        let mut hash = Sha256::new();
        let mut buf = [0; 64 * 1024];
        let mut input = self.reader();
        loop {
            control.checkpoint(0, 0)?;
            let n = input.read(&mut buf)?;
            if n == 0 {
                break;
            }
            file.write_all(&buf[..n])?;
            control.checkpoint(1, n as u64)?;
            hash.update(&buf[..n]);
        }
        if <[u8; 32]>::from(hash.finalize()) != *expected {
            return Err(FactError::Integrity(
                "legacy base component changed after opening".into(),
            ));
        }
        if file.metadata()?.len() == 0 {
            return Ok(Bytes::owned(vec![]));
        }
        // SAFETY: this anonymous file is private and receives no further writes.
        Ok(Bytes::whole(unsafe { memmap2::Mmap::map(&file)? }))
    }
}

struct Reader<'a> {
    source: &'a Pinned,
    pos: u64,
}
impl Read for Reader<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let n = self.source.read_at(out, self.pos)?;
        self.pos += n as u64;
        Ok(n)
    }
}
