# Native binary inputs

`graphite build` reads ELF and thin or universal Mach-O objects and images. An IPA
must contain `Payload/<name>.app/Info.plist`. Automatic IPA detection also checks
the filename extension. Use `--input-format apk-native` for ELF members of an APK.
A build accepts one input package or image. A supplementary `--debug-image`
accepts the Mach-O object in a dSYM bundle's `Contents/Resources/DWARF/` directory.

```sh
graphite frontend describe native
graphite build --input-format ipa Shop.ipa -o shop.graphite
graphite facts select shop.graphite --namespace graphite.native --name LibraryRequest --version 1
graphite facts select shop.graphite --namespace graphite.native --name PackagedCandidate --version 1
graphite build --input-format macho Pay --debug-image Pay.dSYM/Contents/Resources/DWARF/Pay -o pay.graphite
graphite facts select pay.graphite --namespace graphite.native --name DebugCorrespondence --version 1
```

| Question | Evidence |
|---|---|
| Which bytes ship, and where? | A SHA-256 `Artifact` identifies uncompressed bytes. Each ZIP `ContainerEntry` retains its ordinal, exact name bytes, enclosing bundle path when recognizable and a reference to its content. `Image` identifies an occurrence and slice. Equal bytes packaged twice retain both occurrences. |
| Which libraries or symbols does an image request or export? | `LibraryRequest` preserves the image and native load command or `DT_NEEDED`. ELF dynamic dependencies can survive removal of section headers. `Symbol`, `Import` and `Export` reflect their respective tables. Missing original names have unknown coverage. |
| Which packaged image could satisfy a request? | `PackagedCandidate` points to a request and same-CPU-type/subtype image, plus the image-local `RunPath` where applicable. Literal `@loader_path` and image-local `@rpath` rooted at `@loader_path` are supported. Inherited run paths, symlinks, external candidates, loader precedence and runtime binding remain outside this match. |
| Where is a relocation? | A `Relocation` can refer to its image, containing section and target symbol. File offsets start at the slice, section offsets at the section, and linked virtual addresses use the image's own domain. Zero-filled sections can have a size without file bytes. Native packed fixups and complete instruction references are outside the relocation enumeration. |
| Does a supplied dSYM correspond? | `DebugImage` records the supplied slice and match status. `DebugCorrespondence` requires a present UUID and identical Mach-O CPU type and subtype. Source line mapping and DWARF interpretation remain outside this adapter. |

Files and individual uncompressed members up to 512 MiB are supported. Package
expansion is capped at 8 GiB and universal binaries at 4,096 slices. Multi-disk/ZIP64 directories, duplicate entry names
and corrupted required data produce errors before graph publication. The adapter
creates typed dataset records without synthesizing class, method or call nodes.
`facts inventory` reports declared families, counts, run evidence and coverage.
Names have a reversible hexadecimal representation and a text projection when valid UTF-8.

The image reader uses [object 0.41](https://docs.rs/object/0.41.0/object/read/).
The [fixture generator](tests/fixtures/generate.sh) uses LLVM and dSYM tooling.
`cargo test --locked -p graphite-cli --test native_inputs` exercises the checked-in
compiler output through build, archive publication and typed queries.
