//! Exercise the inner graph seal and the outer ZIP inventory independently.
use super::*;
use crate::manifest::GraphSections;
use crate::GraphSource;
use std::fs;

const NAME: &str = "graph.ext.vendor-index";

fn source(root: &Path) -> PathBuf {
    let dir = root.join("source");
    crate::interchange::import_json(
        br#"{"version":1,"methods":[],"nodes":[{"id":0,"kind":"ClassConstant","value":"[I"}],"edges":[]}"#.as_slice(),
        &dir,
    ).unwrap();
    dir
}

fn extend(dir: &Path) -> GraphManifest {
    fs::write(dir.join(NAME), b"abc").unwrap();
    GraphManifest::write_dir_with_extensions(dir, &BTreeMap::from([(NAME.into(), 17)])).unwrap()
}

#[test]
fn opaque_sections_are_page_aligned_bounded_and_preserved_across_layouts() {
    let root = tests::tempdir("sections");
    let dir = source(&root);
    let seal = extend(&dir);
    let path = root.join("graph.graphite");
    let report = pack(&dir, &path).unwrap();
    let container = Container::open(&path).unwrap();
    assert_eq!(container.graph_manifest(), Some(&seal));
    assert!(container.has_supported_node_header());
    assert_eq!(crate::Graph::load(&path).unwrap().node_version(), 4);
    let entry = container.entry(NAME).unwrap();
    assert_eq!(entry.offset % ALIGNMENT, 0);
    assert_eq!(entry.size, 3);
    let offset = entry.offset as usize;
    assert!(container.verify().unwrap().ok());
    let unpacked = root.join("unpacked");
    container.unpack(&unpacked).unwrap();
    assert_eq!(fs::read(unpacked.join(NAME)).unwrap(), b"abc");
    assert_eq!(
        fs::read(unpacked.join(FILE_NAME)).unwrap(),
        fs::read(dir.join(FILE_NAME)).unwrap()
    );
    let repacked = pack(&unpacked, &root.join("again.graphite")).unwrap();
    assert_eq!(report.file_sha256, repacked.file_sha256);
    let (version, bytes) = GraphSource::Container(container)
        .optional_section("vendor-index")
        .unwrap()
        .unwrap();
    assert_eq!(version, 17);
    assert_eq!(&bytes[..], b"abc");
    assert!(
        matches!(bytes, Bytes::Mapped { start, end, .. } if start == offset && end == offset + 3)
    );
    drop(bytes);
    fs::write(unpacked.join(NAME), b"keep").unwrap();
    let error = Container::open(&path)
        .unwrap()
        .unpack(&unpacked)
        .unwrap_err();
    assert!(error.to_string().contains("existing extension"));
    assert_eq!(fs::read(unpacked.join(NAME)).unwrap(), b"keep");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn directory_and_explicit_files_require_sealed_regular_extensions() {
    let root = tests::tempdir("unsealed");
    let dir = source(&root);
    let output = root.join("out.graphite");
    for name in [
        NAME,
        "graph.ext.",
        "graph.ext.bad.id",
        "graph.ext.UPPER",
        "nested/graph.ext.foo",
    ] {
        let file = dir.join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, b"abc").unwrap();
        assert!(pack(&dir, &output).unwrap_err().to_string().contains(name));
        assert!(!output.exists());
        fs::remove_file(file).unwrap();
    }
    fs::remove_file(dir.join(FILE_NAME)).unwrap();
    fs::write(dir.join(NAME), b"abc").unwrap();
    assert!(pack_files(&walk(&dir).unwrap(), &output)
        .unwrap_err()
        .to_string()
        .contains(FILE_NAME));
    extend(&dir);
    fs::write(dir.join(NAME), b"abd").unwrap();
    assert!(pack(&dir, &output)
        .unwrap_err()
        .to_string()
        .contains("differs from graph.manifest"));
    fs::remove_file(dir.join(NAME)).unwrap();
    assert!(pack(&dir, &output)
        .unwrap_err()
        .to_string()
        .contains("but missing"));
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(dir.join("graph.strings"), dir.join(NAME)).unwrap();
        assert!(pack(&dir, &output)
            .unwrap_err()
            .to_string()
            .contains("not a regular file"));
    }
    assert!(!output.exists() && !digest_path(&output).exists());
    fs::remove_dir_all(root).unwrap();
}

// Write a valid outer inventory for the files on disk, bypassing pack's
// graph checks to exercise consumers of third-party containers.
fn external_archive(dir: &Path, output: &Path) {
    let mut zip = Writer {
        out: Vec::new(),
        pos: 0,
        sha: Sha256::new(),
    };
    let parts = walk(dir).unwrap();
    let manifest = directory_manifest(parts.clone()).unwrap();
    let mut entries = Vec::new();
    for (name, path) in parts {
        let data = fs::read(path).unwrap();
        entries.push(
            zip.local_header(&Planned {
                name,
                crc32: crc32fast::hash(&data),
                size: data.len() as u64,
                source: Source::Memory(Vec::new()),
            })
            .unwrap(),
        );
        zip.put(&data).unwrap();
    }
    let data = manifest.render();
    entries.push(
        zip.local_header(&Planned {
            name: MANIFEST_NAME.into(),
            crc32: crc32fast::hash(data.as_bytes()),
            size: data.len() as u64,
            source: Source::Memory(Vec::new()),
        })
        .unwrap(),
    );
    zip.put(data.as_bytes()).unwrap();
    let offset = zip.pos;
    for e in &entries {
        zip.central_header(e).unwrap();
    }
    zip.end(entries.len() as u64, offset, zip.pos - offset)
        .unwrap();
    fs::write(output, zip.out).unwrap();
}

#[test]
fn valid_outer_checksums_cannot_replace_the_graph_writers_seal() {
    let root = tests::tempdir("independent-seals");
    let dir = source(&root);
    let output = root.join("external.graphite");
    let mut sealed = extend(&dir);
    fs::write(dir.join(NAME), b"xyz").unwrap();
    external_archive(&dir, &output);
    let c = Container::open(&output).unwrap();
    let report = c.verify().unwrap();
    assert!(report.entries.iter().all(|e| e.crc_ok));
    assert_eq!(
        report.failures,
        [format!("{NAME}: differs from {FILE_NAME}")]
    );
    assert!(!report.ok());
    assert!(c.unpack(&root.join("bad")).is_err());
    assert!(!root.join("bad").exists());
    assert!(crate::Graph::load(&output).is_err());
    drop(c);

    for (name, spec) in [(NAME, "required 17"), ("graph.metadata", "required 2")] {
        let mut attributes = sealed.attributes.clone();
        attributes.insert(format!("section.{name}"), spec.into());
        fs::write(
            dir.join(FILE_NAME),
            GraphManifest::render(&attributes, &sealed.entries),
        )
        .unwrap();
        external_archive(&dir, &output);
        let error = Container::open(&output).err().unwrap().to_string();
        assert!(
            error.contains(name) && error.contains("unsupported"),
            "{error}"
        );
    }
    sealed.entries.remove(NAME);
    sealed.attributes.remove(&format!("section.{NAME}"));
    sealed
        .attributes
        .insert("storage-format".into(), "1".into());
    fs::write(
        dir.join(FILE_NAME),
        GraphManifest::render(&sealed.attributes, &sealed.entries),
    )
    .unwrap();
    external_archive(&dir, &output);
    assert!(Container::open(&output)
        .err()
        .unwrap()
        .to_string()
        .contains(NAME));
    fs::remove_file(dir.join(FILE_NAME)).unwrap();
    external_archive(&dir, &output);
    assert!(Container::open(&output)
        .err()
        .unwrap()
        .to_string()
        .contains(NAME));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn entry_extents_cannot_alias_another_member_or_the_central_directory() {
    let root = tests::tempdir("section-extents");
    let dir = source(&root);
    extend(&dir);
    let output = root.join("source.graphite");
    pack(&dir, &output).unwrap();
    let bytes = fs::read(&output).unwrap();
    let eocd = bytes.len() - EOCD_LEN - ARCHIVE_COMMENT.len();
    let cd = u32_at(&bytes, eocd + 16) as usize;
    let index = cd
        + bytes[cd..]
            .windows(NAME.len())
            .position(|w| w == NAME.as_bytes())
            .unwrap()
        - 46;
    let local = u32_at(&bytes, index + 42) as usize;
    let mut bad = bytes.clone();
    bad[local + 30] ^= 1;
    assert!(Container::read_central_directory(&bad)
        .unwrap_err()
        .contains("conflicting local header"));
    for (len, reason) in [
        (4u32, "overlapping"),
        (cd as u32, "outside the archive payload"),
    ] {
        let mut bad = bytes.clone();
        for field in [index + 20, index + 24, local + 18, local + 22] {
            bad[field..field + 4].copy_from_slice(&len.to_le_bytes());
        }
        assert!(Container::read_central_directory(&bad)
            .unwrap_err()
            .contains(reason));
    }
    let mut bad = bytes;
    bad[eocd + 10..eocd + 12].copy_from_slice(&u16::MAX.to_le_bytes());
    bad[eocd - 20..eocd - 16].copy_from_slice(&SIG_EOCD64_LOCATOR.to_le_bytes());
    bad[eocd - 12..eocd - 4].copy_from_slice(&u64::MAX.to_le_bytes());
    assert!(Container::read_central_directory(&bad)
        .unwrap_err()
        .contains("zip64"));
    fs::remove_dir_all(root).unwrap();
}
