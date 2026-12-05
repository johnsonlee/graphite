//! An open Windows file can prevent its parent directory from being retired.
//! Copy through bounded buffers into private, delete-on-close file objects.
//! Mappings and future fact reads retain those objects independently of the path.
use super::{changed, File, Handle, Path, PathBuf};
use sha2::{Digest, Sha256};
use std::io::{self, Read, Seek, Write};

pub(super) struct Capture {
    temp: PathBuf,
}

impl Capture {
    pub(super) fn new(root: &Path) -> io::Result<Self> {
        let root = root.canonicalize()?;
        let identity = Handle::from_path(&root)?;
        // Compare directory handles, including when the temporary path uses
        // different case or a junction. Never insert a file in the inventory.
        if let Ok(temp) = std::env::temp_dir().canonicalize() {
            let mut external = true;
            for ancestor in temp.ancestors() {
                if Handle::from_path(ancestor)? == identity {
                    external = false;
                    break;
                }
            }
            if external {
                return Ok(Self { temp });
            }
        }
        let parent = root.parent().ok_or_else(|| {
            io::Error::other("Windows capture needs writable temporary storage outside the graph")
        })?;
        Ok(Self {
            temp: parent.to_owned(),
        })
    }

    pub(super) fn open(&self, path: &Path) -> io::Result<File> {
        let mut source = File::open(path)?;
        let original = Handle::from_file(source.try_clone()?)?;
        let copy = verified_copy(&mut source, &self.temp)?;
        if Handle::from_path(path)? != original {
            return Err(changed());
        }
        Ok(copy)
    }
}

fn verified_copy(source: &mut File, temp: &Path) -> io::Result<File> {
    let mut copy = tempfile::tempfile_in(temp)?;
    let length = source.metadata()?.len();
    let mut buffer = vec![0; 64 * 1024];
    let mut transferred = Sha256::new();
    let mut total = 0u64;
    while total < length {
        let wanted = (length - total).min(buffer.len() as u64) as usize;
        source.read_exact(&mut buffer[..wanted])?;
        copy.write_all(&buffer[..wanted])?;
        transferred.update(&buffer[..wanted]);
        total += wanted as u64;
    }
    let transferred = transferred.finalize();
    for file in [&mut *source, &mut copy] {
        file.rewind()?;
        let mut check = Sha256::new();
        let mut remaining = length;
        while remaining != 0 {
            let wanted = remaining.min(buffer.len() as u64) as usize;
            file.read_exact(&mut buffer[..wanted])?;
            check.update(&buffer[..wanted]);
            remaining -= wanted as u64;
        }
        if file.metadata()?.len() != length || check.finalize() != transferred {
            return Err(changed());
        }
    }
    copy.rewind()?;
    Ok(copy)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::directory::{Backing, DirectorySnapshot};
    use std::{fs, fs::OpenOptions, os::windows::fs::OpenOptionsExt, sync::Arc};

    // Ordinary JVM FileInputStream readers share read/write without sharing delete.
    fn public_reader(path: &Path) -> File {
        OpenOptions::new()
            .read(true)
            .share_mode(1 | 2)
            .open(path)
            .unwrap()
    }

    #[test]
    fn non_delete_sharing_readers_can_open_before_and_after_capture_and_escaped_objects_keep_a() {
        let root = tempfile::tempdir().unwrap();
        let graph = root.path().join("graph");
        fs::create_dir(&graph).unwrap();
        let metadata = graph.join("graph.metadata");
        let future = graph.join("graph.facts.future");
        fs::write(&metadata, b"metadata A").unwrap();
        fs::write(&future, b"future A").unwrap();
        let prior = public_reader(&metadata);
        let snapshot = DirectorySnapshot::capture(&graph).unwrap();
        let after = public_reader(&metadata);
        let after_fact = public_reader(&future);
        assert_eq!(fs::read(&future).unwrap(), b"future A");

        let mapped = snapshot.bytes("graph.metadata").unwrap().unwrap();
        let Some(Backing::File(fact)) = snapshot.entry("graph.facts.future") else {
            panic!("future fact was not retained as a file");
        };
        let fact = Arc::clone(fact);
        drop(snapshot);
        assert_eq!(fs::read_dir(&graph).unwrap().count(), 2);
        fs::write(&metadata, b"independent public write").unwrap();
        fs::write(&future, b"public fact write").unwrap();
        assert_eq!(fs::read(&metadata).unwrap(), b"independent public write");
        drop((prior, after, after_fact));
        let retired = root.path().join("retired");
        fs::rename(&graph, &retired).unwrap();
        fs::create_dir(&graph).unwrap();
        fs::write(&metadata, b"metadata B").unwrap();
        fs::remove_dir_all(retired).unwrap();
        assert_eq!(&*mapped, b"metadata A");
        let mut contents = Vec::new();
        (&*fact).read_to_end(&mut contents).unwrap();
        assert_eq!(contents, b"future A");
        assert_eq!(fs::read(metadata).unwrap(), b"metadata B");
    }

    #[test]
    fn private_copy_releases_its_temporary_file_with_the_last_handle() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source");
        let temp = tempfile::tempdir_in(root.path()).unwrap();
        fs::write(&source, b"source").unwrap();
        let copy = verified_copy(&mut File::open(&source).unwrap(), temp.path()).unwrap();
        let mapped = crate::source::map_file(&copy).unwrap();
        drop(copy);
        assert_eq!(&*mapped, b"source");
        drop(mapped);
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
        assert_eq!(fs::read(source).unwrap(), b"source");
    }
}
