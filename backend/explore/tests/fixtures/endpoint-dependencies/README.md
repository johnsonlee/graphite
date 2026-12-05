# Relationship endpoint fixtures

The JVM producer at `9e566034fdb8e57aa917a8d9c6c9fe404ccc9afd` saved these five graphs. Each archive contains the original 17 component files, verified byte for byte after packing. The archive manifest records their lengths and SHA-256 digests. Both runtimes can read the saved directory after unpacking.

The good graph contains a DATAFLOW arc from node 0 to StringConstant 1 and a CALL arc from node 0 to StringConstant 2. The variants change one dependency of these queries.

| Fixture | Difference |
| --- | --- |
| sid | Node 2 has a complete StringConstant frame and an out-of-range string ID. |
| missing | The CALL arc names the absent node 2. |
| frame | Node 2 is a CallSite with an oversized argument count in a short frame. |
| isolated | Node 2 has the out-of-range string ID and no incident arc. |

The HTTP test exercises scalar and nested values, label filtering and observable errors. Its edge rows use the native endpoint's established JSON representation.

The CALL endpoint queries also project the fixed absent `caller_class` key using
both property and subscript access, and evaluate `generic_type IS NULL`. The good
and invalid-SID variants must produce null, null, and true values, respectively:
these answers do not read the StringConstant value. The established HTTP format
omits null-valued row keys while retaining `columns: ["v"]`, so the first two
responses have `rows: [{}]`; the third has `rows: [{"v": true}]`. The isolated
variant returns no rows. Missing and malformed endpoints must report an integrity
error without publishing rows, even when the requested key would otherwise be absent.

## Regenerate and compare

The checked-in `EndpointFixtureReproductionTest` in the JVM Explorer module retains
this producer construction and the three deliberate byte mutations. It saves each
variant into a fresh directory and compares the complete set of 17 component files,
byte for byte, with this directory's archives. It does not replace these archives.
The current HTTP regression remains the semantic oracle for the query outcomes.

From the repository root, using JDK 17 and the existing JVM test configuration:

```sh
JAVA_HOME=/absolute/path/to/jdk-17 \
JAVA_TOOL_OPTIONS="-Xmx4g -XX:+ExitOnOutOfMemoryError -Dgraphite.correctness.only=true" \
GRAPHITE_ENDPOINT_FIXTURE_OUTPUT=/absolute/path/to/new-directory \
  ./gradlew :explore:test --tests '*EndpointFixtureReproductionTest' --rerun
```

The output directory must not exist and its parent must exist. Without the environment
variable, the same test uses and cleans a temporary directory. Explicit output is
retained on failure for inspection. The original producer source was
`9e566034fdb8e57aa917a8d9c6c9fe404ccc9afd`; the checked-in reproduction is tested
against the preserved component bytes rather than assuming that future serializers
remain byte-identical.

After the component comparison succeeds, the existing CLI can pack the directories:

```sh
for variant in good sid missing frame isolated; do
  graphite pack /absolute/path/to/new-directory/"$variant" \
    -o /absolute/path/to/new-directory/"$variant.graphite"
done
```

The native packer sorts entries and fixes ZIP timestamps, so matching components
and the same packer can reproduce the archive bytes. The component comparison does
not depend on ZIP padding, timestamps or other archive-envelope metadata; a future
packer may change those without changing this fixture's graph data. No archive hash
match is claimed merely from semantic query equivalence.
