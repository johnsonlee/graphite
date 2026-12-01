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
