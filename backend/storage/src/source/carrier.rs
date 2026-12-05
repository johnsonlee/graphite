//! Selection of a flat generation named by the public directory's graph.nodedata.
use same_file::Handle;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;

const PREFIX: &[u8; 9] = b"GRN\xffGDIR\x01";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Header {
    Opaque,
    Flat,
    Generation([u8; 16]),
}

fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

fn header(file: File) -> io::Result<Header> {
    let mut input = file.take(26);
    let mut bytes = [0u8; 26];
    let mut n = 0;
    while n < 4 {
        let got = input.read(&mut bytes[n..4])?;
        if got == 0 {
            return Ok(Header::Opaque);
        }
        n += got;
    }
    if &bytes[..3] != b"GRN" {
        return Ok(Header::Opaque);
    }
    match bytes[3] {
        crate::io::MIN_READABLE_VERSION..=crate::io::CURRENT_FORMAT_VERSION => Ok(Header::Flat),
        255 => {
            while n < bytes.len() {
                let got = input.read(&mut bytes[n..])?;
                if got == 0 {
                    break;
                }
                n += got;
            }
            if n != 25 || &bytes[..9] != PREFIX {
                return Err(invalid("invalid directory generation carrier"));
            }
            Ok(Header::Generation(bytes[9..25].try_into().unwrap()))
        }
        _ => Ok(Header::Opaque),
    }
}

fn observe(path: &Path) -> io::Result<Header> {
    let slot = path.join("graph.nodedata");
    match fs::metadata(&slot) {
        Ok(meta) if meta.is_file() => {
            let found = header(File::open(&slot)?)?;
            if matches!(found, Header::Generation(_)) {
                let entry = fs::symlink_metadata(&slot)?;
                if !regular_entry(&entry) {
                    return Err(invalid("generation carrier must be a regular file"));
                }
            }
            Ok(found)
        }
        Ok(_) => Ok(Header::Opaque),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Header::Opaque),
        Err(e) => Err(e),
    }
}

fn regular_entry(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    metadata.is_file()
}

pub(super) fn is_carrier(path: &Path) -> io::Result<bool> {
    Ok(matches!(observe(path)?, Header::Generation(_)))
}

fn child_name(token: &[u8; 16]) -> String {
    use std::fmt::Write;
    let mut name = String::from(".graphite-gen-");
    for octet in token {
        write!(name, "{octet:02x}").unwrap();
    }
    name
}

fn pin_child(path: &Path) -> io::Result<Handle> {
    #[cfg(unix)]
    let file = {
        use rustix::fs::{open, Mode, OFlags};
        File::from(open(
            path,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )?)
    };
    #[cfg(windows)]
    let file = {
        use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
        let file = fs::OpenOptions::new()
            .read(true)
            .share_mode(3)
            .custom_flags(0x0220_0000) // BACKUP_SEMANTICS | OPEN_REPARSE_POINT
            .open(path)?;
        let meta = file.metadata()?;
        if !meta.is_dir() || meta.file_attributes() & 0x400 != 0 {
            return Err(invalid(
                "generation must be a direct, non-reparse directory",
            ));
        }
        file
    };
    Handle::from_file(file)
}

fn capture<T, E: From<io::Error>>(
    path: &Path,
    selected: Header,
    read: &mut impl FnMut(&Path, Option<&Handle>) -> Result<T, E>,
) -> Result<T, E> {
    let Header::Generation(token) = selected else {
        return read(path, None);
    };
    let child = path.join(child_name(&token));
    let anchor = pin_child(&child)?;
    let slot = child.join("graph.nodedata");
    let meta = fs::symlink_metadata(&slot)?;
    if !regular_entry(&meta) || meta.len() < 8 || header(File::open(&slot)?)? != Header::Flat {
        return Err(invalid("selected generation must contain flat GRN data").into());
    }
    let value = read(&child, Some(&anchor))?;
    if anchor != pin_child(&child)? {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "selected directory was replaced",
        )
        .into());
    }
    Ok(value)
}

/// Discard a capture crossing an observed publication and retry once. A
/// stable descriptor's missing child or failed capture propagates directly.
pub(crate) fn with_selected<T>(
    path: &Path,
    read: impl FnMut(&Path, Option<&Handle>) -> io::Result<T>,
) -> io::Result<T> {
    with_retry(path, |_| true, read)
}

pub(super) fn with_retry<T, E: From<io::Error>>(
    path: &Path,
    retry_error: impl Fn(&E) -> bool,
    mut read: impl FnMut(&Path, Option<&Handle>) -> Result<T, E>,
) -> Result<T, E> {
    let mut selected = observe(path)?;
    for _ in 0..2 {
        let result = capture(path, selected, &mut read);
        if let Err(error) = &result {
            if !retry_error(error) {
                return result;
            }
        }
        let after = observe(path)?;
        if selected == after {
            return result;
        }
        selected = after;
    }
    Err(io::Error::new(
        io::ErrorKind::Interrupted,
        "directory generation changed during capture",
    )
    .into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GraphSource;
    use tempfile::tempdir;

    fn wire(token: u8) -> Vec<u8> {
        [PREFIX.as_slice(), &[token; 16]].concat()
    }

    #[test]
    fn selected_capture_preserves_the_public_location_and_unknown_entries() {
        let temp = tempdir().unwrap();
        let root = temp.path();
        for token in [1, 2] {
            let child = root.join(child_name(&[token; 16]));
            fs::create_dir(&child).unwrap();
            fs::write(child.join("graph.nodedata"), b"GRN\x03\0\0\0\0").unwrap();
            fs::write(child.join("unknown.family"), [token]).unwrap();
        }
        fs::write(root.join("historical-file"), b"old").unwrap();
        fs::write(root.join("graph.nodedata"), wire(1)).unwrap();
        let first = GraphSource::capture(root).unwrap();
        fs::write(root.join("graph.nodedata"), wire(2)).unwrap();
        let second = GraphSource::capture(root).unwrap();
        assert_eq!(first.location(), root);
        assert_eq!(&*first.require("unknown.family").unwrap(), &[1]);
        assert_eq!(&*second.require("unknown.family").unwrap(), &[2]);
        assert!(second.bytes("historical-file").unwrap().is_none());
    }

    #[test]
    fn malformed_carrier_missing_generation_or_nested_carrier_cannot_select_flat_files() {
        let temp = tempdir().unwrap();
        let root = temp.path();
        let slot = root.join("graph.nodedata");
        for bad in [
            wire(1)[..24].to_vec(),
            [wire(1), vec![0]].concat(),
            b"GRN\xffquirk".to_vec(),
        ] {
            fs::write(&slot, bad).unwrap();
            assert!(GraphSource::capture(root).is_err());
        }
        fs::write(&slot, wire(1)).unwrap();
        assert!(GraphSource::capture(root).is_err());
        let child = root.join(child_name(&[1; 16]));
        fs::create_dir(&child).unwrap();
        for invalid in [wire(2), b"GRN\x01".to_vec(), b"opaque graph".to_vec()] {
            fs::write(child.join("graph.nodedata"), invalid).unwrap();
            assert!(GraphSource::capture(root).is_err());
        }
    }

    #[test]
    fn crossing_first_publication_discards_the_flat_capture_and_reselects() {
        let root = tempdir().unwrap();
        let root = root.path();
        let child = root.join(child_name(&[9; 16]));
        fs::write(root.join("graph.nodedata"), b"GRN\x01\0\0\0\0").unwrap();
        fs::create_dir(&child).unwrap();
        fs::write(child.join("graph.nodedata"), b"GRN\x03\0\0\0\0").unwrap();
        let mut captures = Vec::new();
        let selected = with_selected(root, |dir, _| {
            captures.push(dir.to_owned());
            if dir == root {
                fs::write(root.join("graph.nodedata"), wire(9))?;
            }
            Ok(dir.to_owned())
        })
        .unwrap();
        assert_eq!(selected, child);
        assert_eq!(captures, [root.to_owned(), child]);
    }

    #[test]
    fn select_pack_and_fingerprint_read_only_the_selected_flat_inventory() {
        use crate::container::{fingerprint_of, pack, Container, REQUIRED_ENTRIES};
        let tmp = tempdir().unwrap();
        let logical = tmp.path().join("public");
        let selected = logical.join(child_name(&[10; 16]));
        fs::create_dir_all(&selected).unwrap();
        for name in REQUIRED_ENTRIES {
            fs::write(selected.join(name), name.as_bytes()).unwrap();
        }
        fs::write(selected.join("graph.nodedata"), b"GRN\x03\0\0\0\0").unwrap();
        fs::write(selected.join("unknown.family"), b"selected").unwrap();
        fs::write(logical.join("unknown.family"), b"stale").unwrap();
        fs::write(logical.join("graph.nodedata"), wire(10)).unwrap();
        let packed = tmp.path().join("out.graphite");
        let report = pack(&logical, &packed).unwrap();
        let archive = Container::open(&packed).unwrap();
        assert!(archive.verify().unwrap().ok());
        assert_eq!(&*archive.bytes("unknown.family").unwrap(), b"selected");
        assert_eq!(
            fingerprint_of(&logical).unwrap(),
            fingerprint_of(&selected).unwrap()
        );
        assert_eq!(fingerprint_of(&logical).unwrap(), report.fingerprint);
        assert_eq!(
            &*GraphSource::Dir(logical).require("unknown.family").unwrap(),
            b"selected"
        );
    }

    #[test]
    fn physical_pack_preserves_opaque_unknown_and_truncated_grn_bytes() {
        use crate::container::{fingerprint_of, pack, Container, REQUIRED_ENTRIES};
        let tmp = tempdir().unwrap();
        let dir = tmp.path().join("flat");
        fs::create_dir(&dir).unwrap();
        for name in REQUIRED_ENTRIES {
            fs::write(dir.join(name), name.as_bytes()).unwrap();
        }
        for (i, opaque) in [b"GRN".as_slice(), b"GRN\x04payload"]
            .into_iter()
            .enumerate()
        {
            fs::write(dir.join("graph.nodedata"), opaque).unwrap();
            let archive = tmp.path().join(format!("{i}.graphite"));
            let report = pack(&dir, &archive).unwrap();
            assert_eq!(fingerprint_of(&dir).unwrap(), report.fingerprint);
            assert_eq!(
                &*Container::open(&archive)
                    .unwrap()
                    .bytes("graph.nodedata")
                    .unwrap(),
                opaque
            );
            assert!(crate::Graph::load(&dir).is_err());
        }
    }

    #[cfg(unix)]
    #[test]
    fn root_symlink_is_rejected_only_when_its_bytes_select_a_generation() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().join("graph");
        let selected = root.join(child_name(&[2; 16]));
        fs::create_dir_all(&selected).unwrap();
        fs::write(selected.join("graph.nodedata"), b"GRN\x02\0\0\0\0").unwrap();
        let payload = tmp.path().join("node-data");
        std::os::unix::fs::symlink(&payload, root.join("graph.nodedata")).unwrap();
        for flat in [b"GRN\x03\0\0\0\0".as_slice(), b"opaque"] {
            fs::write(&payload, flat).unwrap();
            let source = GraphSource::capture(&root).unwrap();
            assert_eq!(&*source.require("graph.nodedata").unwrap(), flat);
        }
        fs::write(&payload, wire(2)).unwrap();
        assert!(
            matches!(GraphSource::capture(&root), Err(crate::source::SourceError::Io(_, error))
            if error.kind() == io::ErrorKind::InvalidData)
        );
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn selected_node_header_must_be_a_regular_file_even_if_link_contents_are_valid() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().join("graph");
        let selected = root.join(child_name(&[7; 16]));
        fs::create_dir_all(&selected).unwrap();
        let payload = tmp.path().join("outside");
        fs::write(&payload, b"GRN\x03\0\0\0\0").unwrap();
        let slot = selected.join("graph.nodedata");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&payload, &slot).unwrap();
        #[cfg(windows)]
        std::os::windows::fs::symlink_file(&payload, &slot).unwrap();
        fs::write(root.join("graph.nodedata"), wire(7)).unwrap();
        assert!(
            matches!(GraphSource::capture(&root), Err(crate::source::SourceError::Io(_, e))
            if e.kind() == io::ErrorKind::InvalidData)
        );
    }

    #[cfg(unix)]
    #[test]
    fn generation_cannot_be_a_symlink_to_an_external_directory() {
        let root = tempdir().unwrap();
        let external = tempdir().unwrap();
        fs::write(external.path().join("graph.nodedata"), b"GRN\x02\0\0\0\0").unwrap();
        std::os::unix::fs::symlink(external.path(), root.path().join(child_name(&[2; 16])))
            .unwrap();
        fs::write(root.path().join("graph.nodedata"), wire(2)).unwrap();
        assert!(GraphSource::capture(root.path()).is_err());
    }
}
