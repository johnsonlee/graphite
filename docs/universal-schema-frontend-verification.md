# Frontend schema correctness checks

Use two separate checkouts and their respective CLI, JVM importer JAR, emitted-JavaScript frontend and Apple index frontend. Select the same Swift toolchain for both runs. The Apple package requires a working compiler index store. The verification script pins the JVM maximum heap to 8 GiB, and requires a fresh evidence directory. It records the commands, executable/file SHA-256 digests, raw stdout/stderr and final row counts.

```sh
python3 .github/scripts/check-schema-frontend-roundtrip.py \
  --baseline-cli "$BASE_CLI" --baseline-jvm "$BASE_JAR" \
  --baseline-js "$BASE_JS" --baseline-apple "$BASE_APPLE" \
  --candidate-cli "$NEW_CLI" --candidate-jvm "$NEW_JAR" \
  --candidate-js "$NEW_JS" --candidate-apple "$NEW_APPLE" \
  --output "$EVIDENCE"
```

The JS and Swift checks each build two saved graphs. Both revisions query both saved graphs as archives and directories. Each comparison requires the same columns and ordered rows, including every property, endpoint and duplicate. Four queries exercise label counts, call-site properties, edge endpoints/subkinds and parameters. The candidate reader also compares every declared supplementary family's records and coverage across its archive and unpacked directory. Old readers exercise their public graph projection. They cannot inspect the new supplementary dataset. The handoff measures correctness only.

| Fixture | Observation and independent checks |
| --- | --- |
| Three generated JavaScript files in the evidence directory | The source is embedded in the script. A default parameter, explicit `undefined`, empty/repeated/unknown spreads, two unused functions and a malformed selected file exercise distinctions between raw operands, evaluated arguments and partial parse coverage. |
| [AcmeShop](../frontend/apple/Fixtures/AcmeShop) | The first build prepares the compiler index. The second uses the same files and index. The checker asserts independent enum case inventory, protocol declarations, native symbol kinds, protocol and base-class relations, compiler USRs and scoped call arguments. V3 independently preserves parsed argument text, its input digest and the two references and legacy nodes of each unverified position match. |
| [Apple index tests](../frontend/apple/Tests/GraphiteFrontendTests/FrontendTests.swift) | A protocol without nodes survives as a declaration. The header and implementation of an Objective-C method retain two observations with the same USR. Shared-source tests check module-dependent records. |
| [IR importer tests](../frontend/jvm/query/src/test/kotlin/io/johnsonlee/graphite/cli/IrDatasetImportTest.kt) | A synthetic third-party family carries forward and repeated nested node references, an unused family, a class literal, and ordinary/derived call sites. The reopened saved graph and raw tag 16 are checked. Invalid capabilities, inventory counts, origin targets and unsupplied dependency snapshots prevent publication. |
| [Native binary fixtures](../frontend/native/tests/fixtures) | The roundtrip script checks symbol/relocation/library rows and coverage for a relocatable ELF and a sectionless ELF. The native CLI suite also produces IPA/APK packages from checked-in Mach-O/ELF bytes, tests a fat image and a dSYM, and checks a malformed archive cannot replace the existing graph. The fixture generation script records the assembler and linker inputs. |

Additional targeted commands from the candidate checkout:

```sh
frontend/apple/swift.sh test --filter 'SwiftPMFrontendRegressionTests|SharedSourceIndexTests|AppleDatasetTests'
./gradlew :ir:test --tests '*IrReaderTest' :query:test --tests '*IrDatasetImportTest' --tests '*ImportCommandTest'
cargo test --locked -p graphite-cli --test native_inputs
```

These comparisons cover the declared fixture rows. Representative multi-graph service availability, query p50/p95, CPU and RSS require the project-wide workload.
