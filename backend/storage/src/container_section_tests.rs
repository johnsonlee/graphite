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
    assert_eq!(container.try_graph_manifest().unwrap(), Some(&seal));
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
        "GRAPH.EXT.alias",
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

#[test]
fn directory_pack_cannot_drop_a_non_regular_root_seal() {
    let root = tests::tempdir("linked-seal");
    let dir = source(&root);
    let output = root.join("archive.graphite");
    let manifest = dir.join(FILE_NAME);
    let saved = root.join("original");
    fs::rename(&manifest, &saved).unwrap();
    fs::create_dir(&manifest).unwrap();
    assert!(pack(&dir, &output)
        .unwrap_err()
        .to_string()
        .contains(FILE_NAME));
    fs::remove_dir(&manifest).unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&saved, &manifest).unwrap();
        assert!(pack(&dir, &output)
            .unwrap_err()
            .to_string()
            .contains(FILE_NAME));
        fs::remove_file(&manifest).unwrap();
    }
    fs::rename(&saved, dir.join("GRAPH.MANIFEST")).unwrap();
    assert!(pack(&dir, &output)
        .unwrap_err()
        .to_string()
        .contains("alias"));
    assert!(!output.exists() && !digest_path(&output).exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn unpack_refuses_case_aliases_and_claims_extensions_without_overwriting() {
    let root = tests::tempdir("unpack-claims");
    let dir = source(&root);
    extend(&dir);
    let output = root.join("archive.graphite");
    pack(&dir, &output).unwrap();
    let archive = Container::open(&output).unwrap();
    let target = root.join("unpack");
    fs::create_dir(&target).unwrap();
    let alias = target.join(NAME.to_ascii_uppercase());
    fs::write(&alias, b"keep").unwrap();
    assert!(archive.unpack(&target).is_err());
    assert_eq!(fs::read(&alias).unwrap(), b"keep");
    assert_eq!(fs::read_dir(&target).unwrap().count(), 1);
    fs::remove_file(&alias).unwrap();

    // An extension can appear after preflight. The write must still fail.
    let section = target.join(NAME);
    check_unpack_target(&target, NAME).unwrap();
    fs::write(&section, b"late").unwrap();
    assert!(write_unpacked(&section, b"abc", true).is_err());
    assert_eq!(fs::read(&section).unwrap(), b"late");
    fs::remove_file(section).unwrap();

    let outside = root.join("outside");
    fs::write(&outside, b"unrelated").unwrap();
    let seal = target.join(FILE_NAME);
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, &seal).unwrap();
        assert!(archive.unpack(&target).is_err());
        assert!(!target.join(NAME).exists());
        fs::remove_file(&seal).unwrap();
    }
    fs::hard_link(&outside, &seal).unwrap();
    let stale = target.join(format!(".graphite-unpack-{}", std::process::id()));
    fs::hard_link(&outside, &stale).unwrap();
    archive.unpack(&target).unwrap();
    assert_eq!(fs::read(&outside).unwrap(), b"unrelated");
    assert_eq!(fs::read(&stale).unwrap(), b"unrelated");
    assert_eq!(fs::read(target.join(NAME)).unwrap(), b"abc");
    assert_eq!(
        fs::read(&seal).unwrap(),
        fs::read(dir.join(FILE_NAME)).unwrap()
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn pack_does_not_truncate_or_delete_existing_staging_names() {
    let root = tests::tempdir("pack-exclusive");
    let dir = source(&root);
    extend(&dir);
    let output = root.join("archive.graphite");
    for member in [NAME, "GRAPH.EXT.alias", FILE_NAME] {
        let existing = root.join(member);
        fs::write(&existing, b"keep").unwrap();
        assert!(pack(&dir, &existing).is_err());
        assert_eq!(fs::read(&existing).unwrap(), b"keep");
    }
    #[cfg(unix)]
    {
        let sidecar = digest_path(&output);
        std::os::unix::fs::symlink(dir.join(NAME), &sidecar).unwrap();
        assert!(pack(&dir, &output).is_err());
        assert!(sidecar.is_symlink() && !output.exists());
        fs::remove_file(sidecar).unwrap();
    }
    // Both old staging names can survive a kill in a container reusing PID 1.
    let tmp = root.join(format!("archive.graphite.tmp-{}", std::process::id()));
    let stale_digest = digest_path(&tmp);
    fs::hard_link(dir.join(NAME), &tmp).unwrap();
    fs::hard_link(dir.join(NAME), &stale_digest).unwrap();
    let report = pack(&dir, &output).unwrap();
    assert_eq!(fs::read(&tmp).unwrap(), b"abc");
    assert_eq!(fs::read(&stale_digest).unwrap(), b"abc");
    assert_eq!(fs::read(dir.join(NAME)).unwrap(), b"abc");
    assert_eq!(
        fs::read_to_string(digest_path(&output)).unwrap(),
        format!("{}  archive.graphite\n", report.file_sha256)
    );
    assert!(Container::open(&output).unwrap().verify().unwrap().ok());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn scratch_claim_retries_collisions_and_never_reuses_the_target() {
    let root = tests::tempdir("scratch-collisions");
    let target = root.join(".graphite-0000000000000001.tmp");
    let (occupied, mut first) = claim_scratch(&target, [1, 2]).unwrap();
    assert!(!target.exists());
    first.write_all(b"unrelated").unwrap();
    drop(first);
    let (fresh, second) = claim_scratch(&target, [2, 3]).unwrap();
    assert_ne!(fresh, occupied);
    assert_eq!(fresh.parent(), Some(root.as_path()));
    drop(second);
    let collision = claim_scratch(&target, [2, 3]).unwrap_err();
    assert_eq!(collision.kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(fs::read(&occupied).unwrap(), b"unrelated");
    assert!(fresh.exists());
    assert!(!target.exists());
    let missing = root.join("absent").join("out");
    assert_eq!(
        claim_scratch(&missing, [1]).unwrap_err().kind(),
        std::io::ErrorKind::NotFound
    );
    assert!(!missing.parent().unwrap().exists());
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
    let source = GraphSource::Container(c);
    assert!(!crate::manifest::verify(&source).unwrap().is_empty());
    assert!(source.optional_section("vendor-index").is_err());
    drop(source);
    // Loading only the native graph can ignore a same-length change to a
    // hint. GRAPHITE_VERIFY_GRAPHS still checks every byte on that path.
    if crate::manifest::verify_on_load() {
        assert!(crate::Graph::load(&output).is_err());
    } else {
        assert_eq!(crate::Graph::load(&output).unwrap().node_version(), 4);
    }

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

/// Simulate an independently written container whose envelope still has the
/// same grammar and byte inventory but whose graph is newer than this decoder.
fn future_archive(dir: &Path, path: &Path) -> String {
    let file = dir.join(FILE_NAME);
    let mut inventory = GraphManifest::parse(&fs::read(&file).unwrap()).unwrap();
    let version = crate::manifest::CURRENT_STORAGE_FORMAT + 1;
    inventory
        .attributes
        .insert(crate::manifest::STORAGE_FORMAT.into(), version.to_string());
    let text = GraphManifest::render(&inventory.attributes, &inventory.entries);
    let reason = GraphManifest::parse(text.as_bytes()).unwrap_err();
    assert!(reason.contains(&format!("storage format {version}")));
    fs::write(file, text).unwrap();
    external_archive(dir, path);
    reason
}

#[test]
fn future_inventory_can_be_listed_verified_and_extracted_but_never_loaded_as_legacy() {
    let root = tests::tempdir("future-envelope");
    let dir = source(&root);
    let output = root.join("future.graphite");
    let reason = future_archive(&dir, &output);
    check_inspectable_inventory(&root, &dir, &output, &reason);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_new_core_codec_does_not_prevent_inspection_of_a_sealed_archive() {
    let root = tests::tempdir("future-core-codec");
    let dir = source(&root);
    let output = root.join("future.graphite");
    let file = dir.join(FILE_NAME);
    let mut inventory = GraphManifest::parse(&fs::read(&file).unwrap()).unwrap();
    let mut write_codec = |spec: &str| {
        inventory
            .attributes
            .insert("section.graph.metadata".into(), spec.into());
        let text = GraphManifest::render(&inventory.attributes, &inventory.entries);
        let why = GraphManifest::parse(text.as_bytes()).unwrap_err();
        assert!(
            why.contains("graph.metadata") && why.contains(spec),
            "{why}"
        );
        fs::write(&file, text).unwrap();
        external_archive(&dir, &output);
        why
    };
    for spec in ["required 02", "optional 2", "required 2147483648"] {
        let reason = write_codec(spec);
        let error = Container::open(&output).err().unwrap().to_string();
        assert!(error.contains(&reason), "{error}");
    }
    let reason = write_codec("required 2");
    check_inspectable_inventory(&root, &dir, &output, &reason);

    // Unsupported decoding must not short-circuit validation of other declarations.
    inventory.attributes.remove("section.graph.nodedata");
    fs::write(
        &file,
        GraphManifest::render(&inventory.attributes, &inventory.entries),
    )
    .unwrap();
    external_archive(&dir, &output);
    let error = Container::open(&output).err().unwrap().to_string();
    assert!(
        error.contains("missing required declaration for graph.nodedata"),
        "{error}"
    );
    fs::remove_dir_all(root).unwrap();
}

fn check_inspectable_inventory(root: &Path, dir: &Path, output: &Path, reason: &str) {
    let c = Container::open(output).unwrap();
    assert!(c.entries().any(|entry| entry.name == FILE_NAME));
    assert_eq!(c.try_graph_manifest().unwrap_err(), reason);
    let checked = c.verify().unwrap();
    assert!(checked.ok() && checked.entries.iter().all(|e| e.crc_ok));
    let back = root.join("unpacked");
    c.unpack(&back).unwrap();
    for (name, file) in walk(dir).unwrap() {
        assert_eq!(fs::read(back.join(name)).unwrap(), fs::read(file).unwrap());
    }
    for path in [output, &back] {
        let error = crate::Graph::load(path).err().unwrap().to_string();
        assert!(error.contains(reason), "{error}");
    }
    assert!(pack(&back, &root.join("repacked.graphite")).is_err());

    // An unsupported decoder must not hide a damaged member's CRC or cause
    // unpack to leave a partial extraction.
    let offset = c.entry("graph.nodedata").unwrap().offset as usize;
    let mut bytes = fs::read(output).unwrap();
    bytes[offset] ^= 1;
    let broken = root.join("broken.graphite");
    fs::write(&broken, bytes).unwrap();
    let bad = Container::open(&broken).unwrap();
    let report = bad.verify().unwrap();
    assert!(!report.ok());
    assert!(report
        .entries
        .iter()
        .any(|e| e.name == "graph.nodedata" && !e.crc_ok));
    let target = root.join("partial");
    assert!(bad.unpack(&target).is_err());
    assert!(!target.exists());
}

#[test]
fn unknown_storage_format_never_grants_extension_ownership() {
    let root = tests::tempdir("future-extensions");
    let dir = source(&root);
    extend(&dir);
    let output = root.join("future.graphite");
    let reason = future_archive(&dir, &output);
    let c = Container::open(&output).unwrap();
    assert!(c.entry(NAME).is_some());
    assert!(c.verify().unwrap().ok());
    let target = root.join("refused");
    let error = c.unpack(&target).unwrap_err().to_string();
    assert!(error.contains(NAME) && error.contains(&reason), "{error}");
    assert!(!target.exists());
    let src = GraphSource::Container(c);
    assert_eq!(crate::manifest::read(&src).unwrap_err(), reason);
    assert_eq!(src.optional_section("vendor-index").unwrap_err(), reason);
    assert!(crate::Graph::load(&output).is_err());

    // The diagnostic path still requires an intact seal.
    let file = dir.join(FILE_NAME);
    let mut bytes = fs::read(&file).unwrap();
    bytes[0] ^= 1;
    fs::write(file, bytes).unwrap();
    let broken = root.join("bad-seal.graphite");
    external_archive(&dir, &broken);
    assert!(Container::open(&broken).is_err());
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
