//! `facts_generated.rs` (the typed binding) and `facts_descriptor.bin` (the descriptor the
//! unknown-field check reads through) are what `prost-build` generates from
//! `ir/graphite_facts.proto`, in one run: this test generates both again and compares, so
//! neither can drift from the one wire schema or from the other, and nobody edits them by
//! hand. An ordinary build needs neither `protoc` nor `prost-build`: both files are checked
//! in, and the tools are dev-dependencies (`protoc-bin-vendored` brings the compiler, so no
//! system `protoc` is needed either).
//!
//! To regenerate after a change to the proto:
//!
//!     GRAPHITE_REGENERATE_FACTS=1 cargo test -p graphite-storage facts_binding

use std::path::Path;

#[test]
fn the_checked_in_binding_and_descriptor_are_what_the_proto_generates() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    // A directory this run creates: `create_dir` fails on a name that exists, so nothing that
    // was there before is used or removed. No temporary-directory crate is a dependency here.
    let out = (0u32..)
        .map(|n| {
            std::env::temp_dir().join(format!("graphite-facts-binding-{}-{n}", std::process::id()))
        })
        .find(|dir| std::fs::create_dir(dir).is_ok())
        .unwrap();
    let mut config = prost_build::Config::new();
    config
        .protoc_executable(protoc_bin_vendored::protoc_bin_path().unwrap())
        .file_descriptor_set_path(out.join("descriptor.bin"))
        .out_dir(&out);
    config
        .compile_protos(&[root.join("ir/graphite_facts.proto")], &[root.join("ir")])
        .unwrap();
    // One file per proto package.
    let generated = [
        (
            "src/facts_generated.rs",
            std::fs::read(out.join("graphite.ir.v1.rs")).unwrap(),
        ),
        (
            "src/facts_descriptor.bin",
            std::fs::read(out.join("descriptor.bin")).unwrap(),
        ),
    ];
    std::fs::remove_dir_all(&out).unwrap();
    for (path, bytes) in generated {
        let checked_in = Path::new(env!("CARGO_MANIFEST_DIR")).join(path);
        if std::env::var_os("GRAPHITE_REGENERATE_FACTS").is_some() {
            std::fs::write(&checked_in, &bytes).unwrap();
        }
        assert!(
            std::fs::read(&checked_in).unwrap() == bytes,
            "backend/storage/{path} is not what ir/graphite_facts.proto generates; \
             run this test with GRAPHITE_REGENERATE_FACTS=1"
        );
    }
}
