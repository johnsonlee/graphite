use serde_json::Value;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../frontend/native/tests/fixtures")
        .join(name)
}
fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_graphite"))
        .args(args)
        .output()
        .unwrap()
}
fn ok(args: &[&str]) -> String {
    let out = run(args);
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}
fn select(graph: &Path, name: &str) -> (Vec<Value>, Value) {
    let s = ok(&[
        "facts",
        "select",
        graph.to_str().unwrap(),
        "--namespace",
        "graphite.native",
        "--name",
        name,
        "--version",
        "1",
    ]);
    let mut values: Vec<Value> = s
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let summary = values.pop().unwrap();
    assert_eq!(summary["execution_complete"], true);
    (
        values
            .into_iter()
            .map(|line| line["record"].clone())
            .collect(),
        summary,
    )
}
fn build(input: &Path, output: &Path) {
    ok(&[
        "build",
        input.to_str().unwrap(),
        "-o",
        output.to_str().unwrap(),
    ]);
}
fn role<'a>(row: &'a Value, key: &str) -> &'a Value {
    &row["roles"][key]["value"]
}
fn derived_evidence(graph: &Path, row: &Value, rule: &str) -> Vec<graphite_schema::RecordRef> {
    use graphite_schema::qualification::{Basis, Item, Premise, Support};
    use graphite_storage::facts::{
        qualification::{qualified_view, QualifiedView},
        FactInventory, FactStore,
    };
    let store = FactStore::open(&graphite_storage::GraphSource::open(graph).unwrap())
        .unwrap()
        .unwrap();
    let reference: graphite_schema::RecordRef =
        serde_json::from_value(row["reference"].clone()).unwrap();
    let view = qualified_view(&[&store], &reference.scope, &()).unwrap();
    let evidence = view.qualify_record(&reference).unwrap();
    assert_eq!(evidence.support, Support::Grounded);
    assert_eq!(evidence.bases.len(), 1);
    let basis = evidence.bases.first().unwrap();
    assert_ne!(basis.id, "extraction");
    let mut result = None;
    store
        .scan_qualification_controlled(&(), &mut |item| {
            if let Item::Basis {
                id,
                source:
                    Basis::Derived {
                        rule: declared,
                        premises,
                        run,
                        ..
                    },
            } = item
            {
                if id == &basis.id {
                    assert_eq!(declared.namespace, "graphite.native.evidence");
                    assert_eq!(declared.name, rule);
                    assert_eq!(run.as_ref().unwrap().id, "extract");
                    result = Some(
                        premises
                            .iter()
                            .map(|premise| match premise {
                                Premise::Record { reference } => reference.clone(),
                                _ => panic!(
                                    "native candidate premises must reference observed records"
                                ),
                            })
                            .collect(),
                    );
                }
            }
            Ok(())
        })
        .unwrap();
    result.expect("saved derived basis")
}
fn package(path: &Path, files: &[(&str, &[u8])]) {
    let mut zip = zip::ZipWriter::new(File::create(path).unwrap());
    for (name, bytes) in files {
        zip.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap();
}
#[test]
fn elf_relocation_keeps_section_file_and_unresolved_target_separate() {
    let dir = tempfile::tempdir().unwrap();
    let graph = dir.path().join("object.graphite");
    build(&fixture("checkout-elf.bin"), &graph);
    let inventory: Value =
        serde_json::from_str(&ok(&["facts", "inventory", graph.to_str().unwrap()])).unwrap();
    let run = &inventory["inventory"]["runs"][0];
    assert_eq!(run["options"]["call_analysis"], "not_run");
    assert_eq!(run["options"]["source_mapping"], "not_run");
    let sections = select(&graph, "Section").0;
    let text = sections
        .iter()
        .find(|row| role(row, "name") == ".text")
        .unwrap();
    let bss = sections
        .iter()
        .find(|row| role(row, "name") == ".bss")
        .unwrap();
    assert_eq!(role(text, "file_offset"), "64");
    assert!(bss["roles"].get("file_offset").is_none());
    let relocations = select(&graph, "Relocation").0;
    assert_eq!(relocations.len(), 1);
    let r = &relocations[0];
    assert_eq!(role(r, "section"), &text["reference"]);
    assert_eq!(role(r, "section_offset"), "16");
    assert_eq!(role(r, "file_offset"), "80");
    assert!(r["roles"].get("image_address").is_none());
    let symbol = select(&graph, "Symbol")
        .0
        .into_iter()
        .find(|s| s["reference"] == *role(r, "target_symbol"))
        .unwrap();
    assert_eq!(role(&symbol, "name"), "pay");
    assert_eq!(role(&symbol, "undefined"), true);
}
#[test]
fn stripped_elf_dependencies_survive_without_any_section_or_symbol_inventory() {
    let dir = tempfile::tempdir().unwrap();
    let graph = dir.path().join("stripped.graphite");
    build(&fixture("sectionless-elf.bin"), &graph);
    let libraries = select(&graph, "LibraryRequest").0;
    assert_eq!(libraries.len(), 1);
    assert_eq!(role(&libraries[0], "name"), "libpay.so");
    assert_eq!(role(&libraries[0], "command"), "DT_NEEDED");
    let (rows, summary) = select(&graph, "Symbol");
    assert!(rows.is_empty());
    assert!(summary["coverage"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["coverage"]["kind"] == "unknown"));
    let apk = dir.path().join("app.apk");
    package(
        &apk,
        &[
            ("AndroidManifest.xml", b"manifest"),
            (
                "lib/x86_64/libcheckout.so",
                &std::fs::read(fixture("sectionless-elf.bin")).unwrap(),
            ),
        ],
    );
    assert_eq!(graphite_native::detect(&apk), None);
    let packaged = dir.path().join("native.graphite");
    ok(&[
        "build",
        "--input-format",
        "apk-native",
        apk.to_str().unwrap(),
        "-o",
        packaged.to_str().unwrap(),
    ]);
    let image = select(&packaged, "Image").0.remove(0);
    assert!(image["roles"].get("entry").is_some());
    assert_eq!(
        role(&select(&packaged, "LibraryRequest").0[0], "name"),
        "libpay.so"
    );
    assert_eq!(
        role(&image, "artifact")["id"],
        role(&select(&graph, "Image").0[0], "artifact")["id"]
    );
}
#[test]
fn ipa_retains_architectures_and_load_requests_when_packaged_candidates_change() {
    let dir = tempfile::tempdir().unwrap();
    let checkout = std::fs::read(fixture("checkout-fat-macho.bin")).unwrap();
    let pay = std::fs::read(fixture("pay-arm64-macho.bin")).unwrap();
    let mut files: Vec<(&str, &[u8])> = vec![
        ("Payload/Shop.app/Info.plist", b"plist"),
        (
            "Payload/Shop.app/A.class",
            &[
                0xca, 0xfe, 0xba, 0xbe, 0, 0, 0, 61, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            ],
        ),
        ("Payload/Shop.app/Shop", &checkout),
        ("Payload/Shop.app/PlugIns/Widget.appex/Widget", &pay),
        ("Payload/Shop.app/Frameworks/Other.framework/Other", &pay),
    ];
    for expected in [0, 1] {
        if expected == 1 {
            files.push(("Payload/Shop.app/Frameworks/Pay.framework/Pay", &pay));
        }
        let ipa = dir.path().join(format!("shop-{expected}.ipa"));
        package(&ipa, &files);
        assert_eq!(
            graphite_native::detect(&ipa),
            Some(graphite_native::Format::Ipa)
        );
        let graph = ipa.with_extension("graphite");
        build(&ipa, &graph);
        let entries = select(&graph, "ContainerEntry").0;
        let main = entries
            .iter()
            .find(|r| role(r, "name") == "Payload/Shop.app/Shop")
            .unwrap();
        assert!(entries
            .iter()
            .any(|r| role(r, "bundle_path") == "Payload/Shop.app/PlugIns/Widget.appex"));
        let images = select(&graph, "Image").0;
        let slices: Vec<_> = images
            .iter()
            .filter(|r| role(r, "entry") == &main["reference"])
            .collect();
        assert_eq!(slices.len(), 2);
        assert_ne!(
            role(slices[0], "architecture"),
            role(slices[1], "architecture")
        );
        assert_ne!(
            role(slices[0], "slice_offset"),
            role(slices[1], "slice_offset")
        );
        let requests = select(&graph, "LibraryRequest").0;
        assert_eq!(requests.len(), 2);
        assert!(requests
            .iter()
            .all(|r| role(r, "name") == "@rpath/Pay.framework/Pay"));
        let candidates = select(&graph, "PackagedCandidate").0;
        assert_eq!(candidates.len(), expected);
        if let Some(candidate) = candidates.first() {
            let premises = derived_evidence(&graph, candidate, "PackageLoaderPath");
            for role_name in ["request", "image", "run_path"] {
                let expected = serde_json::from_value(role(candidate, role_name).clone()).unwrap();
                assert!(premises.contains(&expected));
            }
            assert_eq!(premises.len(), 4);
            assert!(requests
                .iter()
                .any(|r| r["reference"] == *role(candidate, "request")));
            let provider = images
                .iter()
                .find(|r| r["reference"] == *role(candidate, "image"))
                .unwrap();
            assert_eq!(role(provider, "architecture"), "Aarch64");
            let member = entries
                .iter()
                .find(|r| r["reference"] == *role(provider, "entry"))
                .unwrap();
            assert_eq!(
                role(member, "name"),
                "Payload/Shop.app/Frameworks/Pay.framework/Pay"
            );
        }
        assert!(!select(&graph, "Export").0.is_empty());
        assert!(select(&graph, "Import")
            .0
            .iter()
            .any(|row| role(row, "name") == "_pay"));
    }
}
#[test]
fn invalid_package_and_selector_conflicts_fail_before_publishing() {
    let dir = tempfile::tempdir().unwrap();
    let zip = dir.path().join("not-an-app.ipa");
    package(&zip, &[("dummy", b"x")]);
    assert_eq!(graphite_native::detect(&zip), None);
    let graph = dir.path().join("out.graphite");
    for args in [
        vec!["build", "--input-format", "ipa"],
        vec!["build", "--input-format", "elf", "--lang", "jvm"],
    ] {
        let args = [
            args,
            vec![zip.to_str().unwrap(), "-o", graph.to_str().unwrap()],
        ]
        .concat();
        assert!(!run(&args).status.success());
        assert!(!graph.exists());
    }
}

#[test]
fn supplied_dsym_requires_the_same_architecture_and_present_uuid() {
    let dir = tempfile::tempdir().unwrap();
    let source = fixture("pay-arm64-macho.bin");
    let original = std::fs::read(fixture("pay-dsym.bin")).unwrap();
    for case in ["matching", "other-uuid", "other-cpu"] {
        let mut bytes = original.clone();
        // Independent little-endian Mach-O 64 header and load command oracle.
        assert_eq!(&bytes[..4], &[0xcf, 0xfa, 0xed, 0xfe]);
        if case == "other-cpu" {
            bytes[8] ^= 2;
        } else if case == "other-uuid" {
            let count = u32::from_le_bytes(bytes[16..20].try_into().unwrap());
            let mut at = 32;
            let mut changed = false;
            for _ in 0..count {
                let kind = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
                let size = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().unwrap()) as usize;
                if kind == 0x1b {
                    bytes[at + 8] ^= 1;
                    changed = true;
                    break;
                }
                at += size;
            }
            assert!(changed);
        }
        let debug = dir.path().join("Pay");
        std::fs::write(&debug, bytes).unwrap();
        let graph = dir.path().join(format!("{case}.graphite"));
        ok(&[
            "build",
            "--input-format",
            "macho",
            source.to_str().unwrap(),
            "--debug-image",
            debug.to_str().unwrap(),
            "-o",
            graph.to_str().unwrap(),
        ]);
        let debug = select(&graph, "DebugImage").0.remove(0);
        let status_premises = derived_evidence(&graph, &debug, "DebugMatchStatus");
        let observation = select(&graph, "DebugSliceObservation").0.remove(0);
        let compared = select(&graph, "DebugComparisonInput").0.remove(0);
        assert_eq!(status_premises.len(), 2);
        for input in [&observation, &compared] {
            assert!(status_premises
                .contains(&serde_json::from_value(input["reference"].clone()).unwrap()));
        }
        assert!(observation["roles"].get("match_status").is_none());
        assert_eq!(role(&observation, "uuid"), role(&debug, "uuid"));
        let images = select(&graph, "Image").0;
        let members = role(&compared, "images").as_array().unwrap();
        assert_eq!(members.len(), images.len());
        for (member, image) in members.iter().zip(&images) {
            assert_eq!(member["value"], image["reference"]);
        }
        let pairs = select(&graph, "DebugCorrespondence").0;
        if case == "matching" {
            assert_eq!(pairs.len(), 1);
            let premises = derived_evidence(&graph, &pairs[0], "DebugUuidArchitecture");
            assert_eq!(premises.len(), 2);
            for role_name in ["debug_image", "image"] {
                assert!(premises.contains(
                    &serde_json::from_value(role(&pairs[0], role_name).clone()).unwrap()
                ));
            }
            assert_eq!(role(&pairs[0], "debug_image"), &debug["reference"]);
            assert_eq!(role(&debug, "match_status"), "matched");
            let image = select(&graph, "Image").0.remove(0);
            assert_eq!(role(&pairs[0], "image"), &image["reference"]);
            assert_eq!(role(&image, "uuid"), role(&debug, "uuid"));
        } else {
            assert!(pairs.is_empty());
            assert_eq!(role(&debug, "match_status"), "no_exact_match");
        }
    }
}

#[test]
fn corrupt_slices_and_collapsed_zip_names_cannot_replace_an_existing_archive() {
    let dir = tempfile::tempdir().unwrap();
    let graph = dir.path().join("valid.graphite");
    build(&fixture("checkout-elf.bin"), &graph);
    let saved = std::fs::read(&graph).unwrap();
    let digest = graph.with_extension("graphite.sha256");
    let digest_bytes = std::fs::read(&digest).unwrap();
    let ipa = dir.path().join("duplicate.ipa");
    package(
        &ipa,
        &[
            ("Payload/X.app/Info.plist", b"manifest"),
            ("Payload/X.app/P", b"one"),
            ("Payload/X.app/Q", b"two"),
        ],
    );
    let mut bytes = std::fs::read(&ipa).unwrap();
    let q = b"Payload/X.app/Q";
    let mut changed = 0;
    for offset in 0..=bytes.len() - q.len() {
        if bytes[offset..].starts_with(q) {
            bytes[offset + q.len() - 1] = b'P';
            changed += 1;
        }
    }
    assert_eq!(changed, 2);
    std::fs::write(&ipa, bytes).unwrap();
    let macho = dir.path().join("wrong-slice");
    let mut fat = std::fs::read(fixture("checkout-fat-macho.bin")).unwrap();
    fat[15] ^= 1;
    std::fs::write(&macho, fat).unwrap();
    for (kind, input) in [("ipa", ipa), ("macho", macho)] {
        let result = run(&[
            "build",
            "--input-format",
            kind,
            input.to_str().unwrap(),
            "-o",
            graph.to_str().unwrap(),
        ]);
        assert!(!result.status.success());
        assert_eq!(saved, std::fs::read(&graph).unwrap());
        assert_eq!(digest_bytes, std::fs::read(&digest).unwrap());
    }
    let rows: Value = serde_json::from_str(&ok(&[
        "query",
        graph.to_str().unwrap(),
        "MATCH (m:Method) RETURN count(m)",
        "-f",
        "json",
    ]))
    .unwrap();
    assert_eq!(rows["rows"][0]["count(m)"], 0);
}
