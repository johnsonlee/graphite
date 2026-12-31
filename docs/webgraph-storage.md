# WebGraph Storage Format

[Section design and migration](graph-section-design.md) · [中文设计](graph-section-design.zh.md)

## File Layout

```
graph-dir/
├── forward.*          BVGraph compressed forward adjacency
├── backward.*         Optional BVGraph compressed backward adjacency
├── graph.strings      FrontCodedStringList (deduplicated string dictionary)
├── graph.strings.identity SHA-256 semantic identity of the ordered string dictionary
├── graph.labels       byte[] edge type labels (1 byte per arc)
├── graph.labelprefix  int[] cumulative outdegree values for label lookup
├── graph.nodedata     Sequential node records and optional shared field directory
├── graph.nodeindex    Legacy/compat Node ID -> offset index
├── graph.nodeoffsets  Mmap Node ID -> offset lookup
├── graph.typeindex    Mmap node type -> Node ID ranges lookup
├── graph.metadata     Methods, type hierarchy, enums, annotations, branch scopes
├── graph.types        Optional deduplicated declared types + member bindings (references graph.strings)
├── graph.classoverview Persisted explorer overview summary
├── graph.resources    Persisted text resources, including an explicit empty store
├── graph.callsite-string-index Optional CallSite CSR/trigram query index
├── graph.callsite-string-content.identity SHA-256 identity binding CallSite fields to node offsets
├── graph.branchdefs   Optional branch-side local definitions, bound to graph.metadata by its trailer
├── graph.callsite-ordinals Optional call-site ordinals/origins, bound to graph.metadata
├── graph.declared-keys Optional declared-key summary per node kind, bound to graph.types and to the node layout
├── graph.declared-presence Optional per-node presence bits and per-method shape bytes, bound to graph.types and to the node layout
├── graph.completeness Optional build completeness evidence (artifact roles, class and method statuses), bound through forward.properties
├── graph.comparisons  BranchComparison data for ControlFlowEdges; a writer with none to record (the Rust importer) writes no file, and both readers read that as none
└── graph.manifest     Written last: producer, storage format, and size + SHA-256 of every file above
```

`graph.manifest` is the one inventory of a saved graph: `graphite-graph 1`, then
`@producer <name> <version>` and `@storage-format <n>`, then `sha256  size  name` per file
(the container manifest's line format, so a packed directory carries it as an ordinary
entry and `pack` refuses files that no longer match it), and last `@seal <sha256>`, the
SHA-256 of every byte before that line. The inventory must list every file each writer
produces (`REQUIRED_FILES` in both readers: `forward.graph`, `forward.offsets`,
`forward.properties`, `graph.labels`, `graph.metadata`, `graph.nodedata`,
`graph.nodeoffsets`, `graph.strings`, `graph.typeindex`; the list is defined once, in
`backend/storage/schema/graph-files.txt`, and both readers are tested against it), so a manifest cut at a line
boundary, down to its header, fails instead of certifying the files it still names. Both
readers check the seal and every listed file's presence and size before decoding, refuse a
later storage format by name, and treat a directory without a manifest as a graph written
before it. A graph saved by `graphite.jar import` carries one more attribute,
`@import-header`: the portable part of the header of the Graph IR stream it was imported
from, as a `Header` message of `ir/graphite_ir.proto`, serialized and Base64 on one line.
It holds the schema version, the language, the frontend's name and version, the input's
kind and digest and the `source_dataflow` option, each as the frontend wrote it and present
only where the frontend set it; the input's path and every other option are left out,
because the frontend records paths of the machine it ran on there. The digest is the
frontend's own string: nothing here says which algorithm produced it or what else it
equals. `@producer` stays the writer of the files. A graph loaded from such a directory
keeps the attribute when it is saved again, a packed archive carries it with the manifest,
and a graph that was not imported has none. Files derived after
the save are not listed: a persisted `backward.*` transpose records the manifest digest it
was derived from (`graphite.graph.identity` in `backward.properties`) and is rebuilt when
that is not the directory's current manifest, and a sealed CallSite index is never
rewritten in place. `GraphStore.save` writes the whole directory into a sibling staging
directory and swaps it in, so no file of an earlier graph survives beside a new one. A
target that cannot be renamed (a mount point) is refused and keeps its graph: emptying it
and moving files in one by one would delete the earlier graph first, and a directory left
half way would have no manifest and read as a legacy graph.

### Adding a field to an existing record

Start with the [field registry](../backend/storage/schema/field-ids.txt).
Every key consists of a family, a record kind within that family and a permanent
field number. The families are node, edge, metadata, type and index. Their native
fields retain the existing encodings and fast paths. Reserve 1 through 65535 for
these fields. Append a new optional field from 65536 upward, run
`python3 backend/storage/schema/generate.py` and check in both readers' generated
constants. Retire an allocation in the registry when it goes out of use.
Never change an allocated type or reuse a number.

For example, to store a source column for CallSite 3 on a graph that contains
that ID, the JVM caller can write to a fresh destination.

```kotlin
val key = GraphFieldKey(GraphFieldIds.NODE, GraphFieldIds.NODE_CALL_SITE, GraphFieldIds.NODE_CALL_SITE_COLUMN)
val field = GraphField.sparse(key, mapOf(3L to 0))
GraphStore.saveWithFields(graph, output, listOf(field))
```

The Rust reader obtains a checked view without rebuilding the native records.

```rust
use graphite_storage::field_ids::{NODE, NODE_CALL_SITE, NODE_CALL_SITE_COLUMN};
use graphite_storage::fields::{FieldKey, GraphFields};

let key = FieldKey::new(NODE, NODE_CALL_SITE, NODE_CALL_SITE_COLUMN);
if let Some(column) = graph.field(key)? {
    assert_eq!(column.get_i32(3)?, Some(0));
    assert_eq!(column.get_i32(10)?, None);
}
```

Use `interchange::import_json_with_fields` and `FieldColumn::sparse_i32` to create
the same field during Rust import. On the JVM use `GraphStore.field(graph, key)`
and `value(row)`. The first use checks the payload and its row keys. Reuse the
view for further lookups. A missing field, a missing row, a zero and an empty
byte sequence are distinct. This API stores supplied data. It cannot reconstruct
source locations from bytecode that lacks them.

Only graphs with fields set bit 7 of the node version byte and declare
`@section.graph.nodedata required 2`, `@storage-format 3` and
`@field-directory <sha256>`. Reject a mismatch. The native decoder sees the
low seven bits and only the original record range. All five families share the
remaining bytes of `graph.nodedata`. The [wire layout and evolution rules](graph-section-design.md)
define a 64-byte entry per field and one 24-byte footer. No new archive entry,
record tag or per-node dispatch is needed to add the next optional field.
The full file participates in the graph identity. Ordinary graphs have no field
directory and use their existing node header.

A JVM save of a loaded graph retains unmentioned fields, including unknown wire
types. Keep the immutable source available until completion. Use a new number
for a different encoding. A fresh analysis may assign different node IDs and
must use a fresh path when a rebuild would discard fields. All existing save
limits apply, including the bound on sparse node IDs. Unknown required fields
are rejected before query execution. Introduce a required decoder in both
implementations before writing a field that changes existing answers.

### Independently versioned sections

A section is a named file in the same sealed inventory. The name identifies its
type. The entry gives its length and SHA-256. The byte range begins at zero for a
directory file and at the validated, page-aligned ZIP payload offset for a packed
graph. No second copy of the bytes or offsets is needed. A declaration precedes
the entry list, for example

```text
@storage-format 3
@section.graph.metadata required 1
@section.graph.nodedata required 1
@section.graph.ext.source-spans optional 2
```

The last number is the local codec version. For native sections, codec 1 delegates
to the existing file header. Node and metadata records keep their own v3 or v4
encoding and can be mapped in place. A graph with parallel relations also declares
`@section.graph.parallel required 1`. Never encode information needed for correct
queries as an optional hint.

| Graph | New readers | Earlier readers |
|---|---|---|
| Legacy directory or archive without section declarations | Existing record readers, including v3 and v4 | Unchanged, subject to their own file versions |
| New native files only | Manifest format 1, or 2 with parallel relationships | Readers of those formats ignore the extra attributes |
| One or more extensions | Manifest format 3 for all such graphs, independent of the number of extensions and their versions | Format 1/2 readers reject the graph before they can discard unfamiliar data |
| Unknown required section, missing declaration or unsupported native codec | Refuse before use | Older readers must never receive a new required feature under a legacy format |

An archive can have a valid inventory even when its graph requires a newer
decoder. For example, an archive with `section.graph.metadata required 2`
and no external extensions can still be listed, verified and unpacked.
Unpacking verifies the archive and the graph seal before writing any files.
Graph loading and repacking still reject the unknown codec. Malformed codec
declarations and missing required entries remain errors. An unsupported codec
cannot authorize extraction of a reserved `graph.ext.*` file.

Group fields that are read and updated together in the same payload. See the
[placement criteria](graph-section-design.md#where-to-put-a-new-field).
Use `graph.ext.<id>` for an independent payload. IDs match `[a-z][a-z0-9-]{0,62}`.
Versions are decimal integers from 1 to 2147483647 without leading zeros. Add or
revise an optional payload by changing its own declaration. No edit to the global
format, core record schema or ZIP allowlist is needed. The one-time format 3
boundary protects manifest-aware readers that predate section negotiation. Pre-manifest readers require a deployment boundary. A future required
feature needs a decoder and a capability check in both readers. A fundamental
change to the envelope itself could still need a new format.

On the JVM, pass `GraphExtension` streams to `GraphStore.saveWithExtensions`.
Call `GraphStore.updateExtensions(graph, replacements, removals)` to replace or
remove existing IDs in the original sealed directory. Unmentioned IDs survive.
Reload after publication before making another edit. Stale handles are rejected.
Use `GraphManifest.readExtension(dir, id)` for an in-memory copy. Rust writers put
the files in a staging directory and pass a map of full names to versions to
`GraphManifest::write_dir_with_extensions`. Import `manifest::GraphSections` and
call `source.optional_section(id)` for a checked, mapped slice. Check the returned
version before using the data. Each call verifies the payload. Retain the checked
slice for the same immutable generation if several requests use it.
Missing data is distinct from an empty payload.

Both loaders check the size of an unused extension. Access, explicit verification and republication check its digest.
An unsealed extension, linked extension, inconsistent inventory or failed digest
prevents use. Packing and unpacking preserve the original bytes. Saving a loaded
graph on the JVM preserves its opaque sections or refuses the operation if their
source changed. Rebuilding a different graph in place does not authorize deleting
unknown data. JVM `build` and `import` check the manifest for fields and optional
extensions before reading bytecode or IR. Publication checks the destination
again. Use a fresh output for such a rebuild.

### Derived indexes

The following query-index and backward-adjacency behavior describes the JVM reader.
The Rust reader builds forward/backward CSR in memory, does not use `backward.*` or
`graph.labelprefix`, and rejects an incompatible present CallSite query index.

The production `graphite build` command prepares `graph.callsite-string-index` while saving the
graph. A mapped load restores its primitive arrays lazily under the shared CallSite-index heap
budget, so unrelated Method queries retain no CallSite-index heap and the first broad CallSite
string query does not rebuild or rescan it. The two identity files are generated from the core
graph while saving, so restoring the optional index compares its complete graph identity without
moving that scan onto the first online query. Direct library callers can request the same build artifact with
`GraphStore.save(..., prepareCallSiteStringIndex = true)`; the default library save omits this
optional query cache to preserve the existing save and storage contract.

Wide split queries restore and validate the existing `graph.callsite-string-index` under its shared
heap budget, then reuse its exact trigram candidates and property membership for segmented raw
CallSite scans. No additional persisted lookup format is required. A missing, incompatible,
corrupt, or budget-denied index still fails open to the raw-scan correctness path.

For legacy graphs, or when the sidecar is missing or invalid, a relevant query builds the index in
memory and atomically persists it when that complete index is released or the mapped graph closes.
Budget denial, cancellation, or an unwritable directory preserves the raw-scan correctness
fallback. Set `-Dgraphite.webgraph.prepareCallSiteStringIndexOnLoad=true` to prepare a missing index
before `loadMapped()` returns, or `false` to disable persisted restore and best-effort persistence.

`GraphStore.save()` writes only `forward.*`. Backward adjacency is loaded from
`backward.*` when those files already exist; otherwise the first `incoming()`
query builds the transpose from `forward.*`, tries to store it as compressed
`backward.*`, reloads a compressed graph, and lets the temporary uncompressed
transpose be collected. If the graph directory is not writable, the current
process still uses a transient compressed graph; it just cannot reuse
`backward.*` across later processes. Forward-only queries still do not pay
transpose construction during load.

## File Relationships

The diagrams describe the current on-disk layout. Solid arrows show references or reader
lookups; dashed arrows show digest/identity bindings. An arrow does not mean a filename is
stored in the referring record. `Node ID`, `string ID`, and declared `type ID` are separate
index spaces. `graph.typeindex` indexes **node kinds**, not declared JVM types.

### Core records and lookups

```mermaid
flowchart TB
    subgraph NodeRecords["Node records and indexes"]
        TI["graph.typeindex<br/>node kind → Node IDs"]
        NI["graph.nodeindex / graph.nodeoffsets<br/>Node ID → byte offset"]
        ND["graph.nodedata<br/>node records, erased field/parameter/return types"]
        TI -->|"Node IDs"| NI
        NI -->|"byte offsets"| ND
    end

    subgraph Edges["Edges"]
        F["forward.*<br/>outgoing adjacency"]
        B["backward.*<br/>optional incoming adjacency"]
        LP["graph.labelprefix<br/>per-node arc ranges"]
        L["graph.labels<br/>one label per forward arc"]
        C["graph.comparisons<br/>control-flow comparison data"]
        F -->|"JVM transpose, built on demand"| B
        F -->|"forward arc order"| L
        LP -->|"start/end offsets"| L
    end

    M["graph.metadata<br/>methods, hierarchy, annotations, branch scopes"]
    O["graph.classoverview<br/>class counts and class-level edges"]
    R["graph.resources<br/>own UTF-8 paths/sources and resource bytes"]
    S["graph.strings<br/>shared deduplicated string dictionary"]

    F -->|"source/target Node IDs"| ND
    B -->|"source/target Node IDs"| ND
    C -->|"edge endpoint and comparand Node IDs"| ND
    M -->|"branch condition/comparand/membership Node IDs"| ND
    ND -->|"string IDs"| S
    M -->|"string IDs, including erased method types"| S
    O -->|"class-name string IDs"| S
    R ---|"logical path/source association"| ND
```

`graph.labelprefix` can be reconstructed from forward outdegrees. The backward graph uses
the forward edge labels; it has no separate label file. `graph.resources` stores its own
text and bytes and does not reference `graph.strings` or store Node IDs.

### Declaration types, sidecars and integrity bindings

```mermaid
flowchart TB
    P["forward.properties<br/>authoritative declared-type and node-layout bindings"]
    K["graph.declared-keys<br/>declared-key partitions per node kind"]
    R["graph.declared-presence<br/>presence bit per node id, shape byte per method"]
    T["graph.types<br/>type expressions + field/method/class bindings"]
    M["graph.metadata"]
    N["graph.nodedata"]
    D["graph.branchdefs<br/>branch-side/local definition triples"]
    Q["graph.callsite-ordinals<br/>Node ID → ordinal / origin Node ID"]
    S["graph.strings"]
    SI["graph.strings.identity"]
    CI["graph.callsite-string-content.identity"]
    I["graph.callsite-string-index<br/>optional CSR/trigram query index"]

    P -.->|"SHA-256 of complete type file"| T
    P -.->|"SHA-256 of complete graph.nodedata (node layout)"| N
    K -.->|"copies of both bindings; own SHA-256 trailer"| P
    R -.->|"copies of both bindings; own SHA-256 trailer"| P
    K -->|"first Node ID and count per partition"| N
    R -->|"bit per Node ID; byte per method-index position"| N
    T -.->|"embedded SHA-256 of complete metadata file"| M
    T -->|"table-local type IDs: arguments, owner, component, bindings"| T
    T -->|"scope: class or method declaration row ID"| T
    T -->|"v5 erased field type / method signature → type IDs"| T
    T -->|"shared string IDs: atomic names; legacy descriptor/scope/kind text"| S
    T -.->|"embedded SHA-256 of actual serialized string-table bytes"| S
    T ---|"full field/method key lookup"| N
    T ---|"full method key lookup"| M
    M -.->|"GRX trailer: branch payload digest"| D
    M -.->|"GRB section: ordinal index digest"| Q
    D -->|"local/constant Node IDs; scope order follows metadata"| N
    Q -->|"call-site and origin Node IDs"| N
    I -->|"string IDs"| S
    I -->|"CallSite Node IDs"| N
    SI -->|"input to combined identity"| CI
    SI -.->|"save-time semantic hash snapshot"| S
    I -.->|"compare saved content identity"| CI
    CI -.->|"snapshot of CallSite count, Node IDs, offsets and indexed string IDs"| N
```

A full member key is the declaring class, member name and **complete JVM descriptor**,
including the return type for methods. The structural writer emits `graph.types` v5.
Atomic names reference the shared `graph.strings` table; field keys reference an
erased type row and method keys reference a deduplicated erased signature
(parameter type IDs and return type ID). The complete descriptor is reconstructed
on demand, preserving array dimensions and covariant bridge methods. Kind and
variance are byte enums; scope references a class or method declaration row in
`graph.types`, with its textual form reconstructed on demand.
It contains no local string dictionary or Node IDs. Type references still point
to its own deduplicated expression rows, in an ID space separate from string IDs.
Readers also accept v4 with textual member descriptors, v3 with shared text IDs,
v2 with its file-local UTF-8 dictionary and v1 with inline text. Tables without
exact structural erased keys retain v4; nonrepresentable legacy scopes retain v3.
Fields, parameters and returns resolve that binding using their erased declaration key.
A formatted value such as `List<User>` is rendered on demand rather than stored as a string.

For example, `Map<String, List<Foo>>` uses the existing name entries for
`java.util.Map`, `java.lang.String`, `java.util.List` and `Foo`. Its type rows can
be represented as follows (irrelevant columns are omitted):

| Type ID | Kind | Name string ID | Argument type IDs |
|---|---|---|---|
| T0 | class | ID of `java.lang.String` | [] |
| T1 | class | ID of `Foo` | [] |
| T2 | class | ID of `java.util.List` | [T1] |
| T3 | class | ID of `java.util.Map` | [T0, T2] |

A field, parameter or return binding references T3; another occurrence of the same
expression reuses T3. Neither `List<Foo>` nor `Map<String, List<Foo>>` needs a
string-table entry. A name found only in a generic signature is collected into the
shared dictionary if it is not already present. Kind and variance are enums and
need no string-table entry. The table above shows the decoded kind. Version 5
also avoids adding composed member descriptors and scopes to the dictionary.
Existing node and metadata strings keep their original representation.

The `graph.types` binding is authoritative in `forward.properties`: no binding means a
legacy graph and any orphan type file is ignored; a binding with a missing or mismatched
file is a load error. The embedded metadata digest prevents attaching the table to another
metadata file. Versions 3–5 also bind the actual serialized bytes of the string table
used for decoding; `graph.strings.identity` alone cannot satisfy this binding. JVM
loading validates the complete table and retains mapped rows/indexes;
Rust loading decodes the table into memory with graph-local shared strings. See [Declared JVM types](declared-types.md)
for the complete wire format and query properties.

The CallSite identity files are snapshots generated while saving the graph.
Normal index restore compares the saved combined identity; it does not recompute these
identities by hashing the core files. When snapshots are absent, the JVM computes the required
identity from core data. The combined identity includes the ordered-string
identity, CallSite count, and each CallSite's Node ID, byte offset and four indexed string IDs.

The other sidecars have their own policies described below. On the JVM, an unusable query
index falls back to raw scanning and unusable branch definitions fall back to empty lists.
Rust rejects an incompatible present query index and ignores branch-definition semantics.
Unavailable call-site ordinals read as null. The two declared-type sidecars are indexed by node
id, so they are bound to two things the save records in `forward.properties`: the SHA-256 of
`graph.types` (`graphite.declaredTypes.sha256`, which the load verifies against the file) and the
SHA-256 of `graph.nodedata` as the save wrote it (`graphite.nodeLayout.sha256`, the node layout:
which node, with which members, sits at which id; compared, never recomputed, by either reader).
Each sidecar carries a copy of both digests in its header and ends with the SHA-256 of its own
bytes. A sidecar naming another table or another node layout reads as absent, so two graphs with
one table and different node ids never accept each other's; `graph.types` binds `graph.metadata`
and `graph.strings` but not the node data, which is why the layout binding exists at all.
`graph.declared-keys` is the native reader's declared-key summary: refused when it does not
hash, when a tag's two partitions do not add up to that tag's node count or a partition's first
id is not a node of the tag (checked at load against the type index), or when its member counts
are not the table's (checked when the table is read); in every such case the reader computes
the partitions from the table and the nodes. `graph.declared-presence` (JVM reader) holds one bit
per node id, set when the Field, Parameter or Return node has a row, and one byte per method of
the method index (0 without a row, else 1 + the presence flags); it must cover exactly the node
id capacity and the method count of the graph it is read beside, and a bound file that no longer
hashes or does not is a load error for the presence question, never a different answer. The
ordinal index also contains hashes for its entry blocks; the diagram shows the file-level binding
rather than those internal blocks.

`graph.completeness` is the build's completeness evidence, see
[Dependency Bodies and Completeness Evidence](analysis-completeness.md): the analysis scope,
every artifact with its role, every class of the view with its status, every method not analysed
completely, and the duplicate class definitions. It names classes and methods, never node ids,
so it carries the node-layout binding and its own SHA-256 trailer, which the save records in
`forward.properties` (`graphite.completeness.sha256`) to tie the evidence itself to the save that
wrote it; the payload between them is gzip-compressed, since it is mostly class names.
A file whose trailer is not the one recorded, or that carries another node layout, reads as absent; a bound file that does not hash, inflate or
parse is a load error for the evidence, never an answer. Status and role codes index a name table
in the file, so a value added by a later writer still reads as itself. The JVM reads it on the first
`Graph.analysisCompleteness()` call. The Rust reader also decodes the evidence on demand.

## Binary Format

### Header (all Graphite files)

4-byte header: 3-byte magic prefix + 1-byte version, packed as one `int`.

| File | Magic | Header |
|------|-------|--------|
| graph.types | `GTY` | `0x47545905` (structural version 5; legacy fallback writes v4/v3; readers also accept v1–v4) |
| graph.metadata | `GRM` | `0x47524D03`, or `0x47524D04` when it holds a fact inventory (trailer `GRX` `0x47525801`, synthetic identities `GRS` `0x47525301`, ordinal binding `GRB` `0x47524202`, last) |
| graph.nodedata | `GRN` | `0x47524E03`, or `0x47524E04` when the graph holds a class literal. A sealed field directory adds `0x80` to the last byte |
| graph.nodeindex | `GRI` | `0x47524903` |
| graph.nodeoffsets | `GRL` | `0x47524C03` |
| graph.typeindex | `GRT` | `0x47525403` |
| graph.classoverview | `GRO` | `0x47524F03` |
| graph.comparisons | `GRC` | `0x47524303` |
| graph.resources | `GRR` | `0x47525201` |
| graph.callsite-string-index | `GRCS` | `0x47524353` |
| graph.branchdefs | `GRD` | `0x47524401` |
| graph.callsite-ordinals | `GRQ` | `0x47525104` |

Node data and metadata name their format by content. A graph of the kinds every version-3 reader decodes keeps
the version-3 format: the same header, layout and answers. A graph that holds a class literal (tag `16`) is
written as node data version `4`, and a metadata that holds a fact inventory as metadata version `4`. Readers accept legacy
version `1` and transitional version `2` data from stable releases and decode legacy annotation payloads; a graph
re-saved by a current build is written as the lowest version its content allows. A reader that predates a
version refuses the file by name and version instead of decoding it. The independent `graph.resources` format
remains at version `1`.

`graph.callsite-ordinals` is an independent version `4` sidecar: `int32 header`, a copy of the 32-byte binding
digest, then the index the binding is the SHA-256 of (`int32 count`, `int32 originCount`, the node id heading
each block of 256 ordinal entries, and the SHA-256 of each 2048-byte block of the entries), then the entries:
per call site `int32 nodeId, int32 ordinal`, ascending by node id, then per derived call site resolved from
another `int32 nodeId, int32 origin`, ascending by node id. The origins sit apart so that decoding a call site,
which reads its ordinal, searches no more than before. The ordinal is
the rank of the call among the invokes of the same callee in the same calling method's bytecode, in statement
order from `0`, every invoke, including the boxing and unboxing calls the graph shows as dataflow rather than
as call sites, so `(caller_signature, caller_descriptor, callee_signature, callee_descriptor, ordinal)` names one call site and keeps naming it
while the method's other statements change; a call the frontend derived rather than read from the bytecode (a function value's dispatch resolved
to its body, a lambda body reached through `invokedynamic`, the methods a function object implements) counts
apart, from `-1` downwards. It is a file of its own rather than a field of the `CallSite` record because the
record format is what every reader shares: the benchmark gates query the candidate's graphs with the base
revision's code, and a format version it does not know fails the whole comparison, while a file it never
opens costs nothing. Both loaders give a `CallSite` node its ordinal as they decode it, using
an indexed search over the retained sidecar bytes. Both hash the index at load; Kotlin validates
entry blocks lazily and Rust validates every block up front. A graph without the sidecar, or
with an invalid sidecar (for example, wrong header or truncated data), reads every ordinal as
`null`. The sidecar is bound to the graph it describes the way `graph.branchdefs` is: the same digest is the
last section of `graph.metadata` (`GRB`, 36 bytes, written after the trailer and the synthetic identities, so
a reader finds it by looking at the file's tail without parsing the metadata, and a reader that predates it
stops at its header). A writer that does not know the sidecar rewrites `graph.metadata` without that section,
and the sidecar it leaves behind, whose ordinals would attach to the reused node ids of another graph, no
longer binds and is ignored with one warning; a current save removes the old sidecar before it writes
anything and writes the sidecar and the binding only when some call site has an ordinal. Both readers hash
the index and compare that to the binding, not the copy of the digest in the sidecar's header, and then each
block of entries against the digest the index holds for it (the mapped Kotlin reader on the block's first
touch, the Rust reader for every block as it parses them): the entries are what a `select` folds by, and a
header is no proof of the bytes behind it. Every fresh mapping hashes the index, and every block it reads: a
path, a size and a modification time are no content identity (a file replaced by other bytes of the same
length can keep both), so nothing short of the hash admits the entries. Hashing the whole sidecar per mapping
instead cost the cold rows of the slow-query-shapes gate 15–20% per query on a 14-megabyte sidecar; the index
is a sixty-fourth of the entries, and a lookup proves one 2-kilobyte block.
### Class literals (node tag 16)

A class literal (`Payload.class`, `Payload[].class`, `int[][].class`) is a `ClassConstant` node, record tag `16`,
whose only field is the string table index of the referenced type's JVM descriptor (`Lsample/Payload;`,
`[Lsample/Payload;`, `[[I`): the same layout as a `StringConstant`, a different tag. It carries the `ClassConstant`
and `Constant` labels, `value` is the descriptor, and both engines read `value` from the record at a fixed offset
(the Rust raw string column and the Kotlin mapped string index), so equality, `STARTS WITH`, `IN`, `CONTAINS` and
`ENDS WITH` over it take the same paths as over a string's value. A graph that holds a class literal is written as
node data version `4` (`backend/storage/schema/node-records.txt`, `format 4 16-16`); a graph without one stays
version `3`.

Compatibility: graphs built before tag `16` existed hold each class literal as `IntConstant(0)` (the frontend's
fallback for constants it did not model), so the type is not in the file and no reader can recover it; rebuild
the graph to get `ClassConstant` nodes. A reader that predates node data version `4` refuses a graph that holds a
class literal by its header (`unsupported format version 4 in graph.nodedata`; the JVM reader: `Unsupported
GraphStore format version 4`). Releases 2.18.0 and 2.19.0 are such readers. 2.19.0 decodes a class literal in a
version-3 graph it wrote itself and refuses the version-4 graph a newer writer saves, so read new graphs with a
current CLI or library. The tag has a version of its own because a reader that lists a kind's nodes from
`graph.typeindex` skips an entry it does not know: the native 2.18.0 reader, given a version-3 graph that held
the tag, listed no class literal at all, a wrong answer where a refusal is the correct one.

### The fact inventory (metadata version 4)

A graph can carry facts no node kind, edge family or metadata section models: a serialized `FactInventory`
(`ir/graphite_facts.proto`), written as the last fixed section of `graph.metadata` (`int32 length`, then the
bytes) before the optional sections, so the ordinal binding stays the file's tail. A metadata that holds one is
version `4`; a version-4 metadata without a whole, non-empty inventory is an integrity failure, not a graph
without facts. The Kotlin mapped loader pins format-4 metadata and reads the sections when asked;
malformed inventory framing fails that read. Both readers check the contract and node references on
the first stored fact selection. Ordinary queries use the graph's specialized records. Saves validate
the inventory before publishing. A frontend
supplies an inventory in its Graph IR stream (`Chunk.facts`), which then declares schema version `2`; so does a
stream that carries a class constant or a call site's ordinal or origin. An importer that predates version `2`
refuses the stream.

The Apple frontend supplies one family, `apple:call-occurrence@1`: what the compiler's index says of each call
the graph holds, one record per `CallSite` node. The index identifies a call by its module, the USRs of the
calling and the called symbol, and a file, line and UTF-8 column; the `CallSite` node keeps the two symbols as
descriptors and the line, as before, and its projection is unchanged. The record keeps the rest: `call_site`
(the node), `module`, `callee_usr`, `caller_usr` (absent for a call at top level), `file`, `line` and
`utf8_column` (the index's own numbers, 1-based, the column counted in UTF-8 bytes, as 64-bit integers so that
no coordinate is narrowed; the node's own `line` is the legacy field and is unchanged). `file` is relative to
the package or the Xcode project's directory; a file outside it, and every file of a build that has no project
root (an index store read with explicit sources), has no `file` rather than a path of the machine the frontend
ran on. A record without a `file` holds raw index coordinates only: they are not a portable location, since they
do not say which file they are in. `explicit_arguments` carries ordered references to the argument nodes
when the frontend matched the call to source syntax. An empty list records a matched zero-argument call.
An absent field indicates an unmatched call. The family's coverage is unknown because the index lists the calls it
resolved. A build that reads a call writes the inventory and declares
IR schema version 2, which `graphite.jar import` before this change refuses (`IR schema version 2 is not 1`):
the Apple frontend and the jar are installed as a pair, and a newer frontend with an older jar fails at the
import instead of saving a graph without the records. A build that reads no call writes the version-1 stream
every importer reads.

Twelve definitions are not stored: a reader derives them from what the graph already holds, and their identities
and roles are stated once in `backend/storage/schema/fact-definitions.txt` and generated for both readers:
`graphite:enum-declaration@1`, `graphite:class-origin@1`, `graphite:artifact-dependency@1`,
`graphite:analysis-scope@1`, `graphite:method-analysis-gap@1`, `graphite:class-analysis-gap@1`,
`graphite:synthetic-identity@1`,
`graphite:duplicate-class@1`, `graphite:analysis-artifact@1`, `graphite:type-supertypes@1`,
`graphite:type-subtypes@1` and `graphite:method-body-gap@1`. A stored family cannot use these identities. Only
an attested method-body-gap inventory declares complete coverage.

`graphite:type-supertypes@1` and `graphite:type-subtypes@1` are the two type hierarchy tables of
`graph.metadata`, each as it is stored: one record per entry, the type and the set of types the entry lists.
They are the tables `supertypes(type)` and `subtypes(type)` already answer from, read with the same rule (the
last row of a type the table lists twice, a repeated name once), and neither is derived from the other. An
entry that lists no type, which the interchange importer writes when it is given one, is a record with an
empty list; a type without an entry has no record. The lookups answer both with nothing, as they did. A save
keeps such an entry. The relation's kind is not in these tables and is not said, and the coverage is unknown:
a record states what was recorded, not that the type has no other relation.

`graphite:analysis-artifact@1` is the artifact section of `graph.completeness`: one record per artifact the
build read classes from, with the producer's name for it, its role (`APPLICATION`, `LIBRARY`, `PLATFORM`) and
whether the producer saw class entries under `META-INF/versions/` in it. Until now only the Kotlin library
accessor returned these; the Rust reader kept the name and role without a way to ask for them and discarded
the flag. The file and its writer are unchanged, and the Rust reader reads nothing it did not read before.
A graph without the evidence returns `ABSENT`. Evidence that lists no artifact returns an empty list under unknown coverage.

`graphite:method-body-gap@1` is the exception in both respects, because it is derived from a stored statement
and not from metadata alone (`analysis-completeness.md`, "Known gaps under the attested scope"). A graph holds
it only while it answers `graphite:method-gap-enumeration@1`, and answers `ABSENT` otherwise; its coverage is
that statement's; and each record refers to the statement's record. Its `reason` role is computed from the
recorded status by one table of the definitions file (a `derive` line), generated for both readers, and a
status the table does not map is an error in either. Nothing is written for it: no file, format or contract
version changes, so a graph saved before it existed answers it once read by a reader that derives it.

`graphite:duplicate-class@1` is the duplicate class section of `graph.completeness`, which the Rust reader
used to walk past and no query could reach: one record per class name that more than one archive of the input
defines, with those archives as `sources` in the order the evidence records them. That order is the
producer's (the runtime's load order where the input declares one, the listing order otherwise) and is kept
as recorded, not sorted. It does not say which definition the graph holds: that is the class's recorded
origin (`graphite:class-origin@1`), and the record's `class_origin` role refers to that origin record when
the same graph recorded one and it is one of `sources` (see "Record references" below); otherwise the role
is missing. The file and its writer are unchanged. The Rust reader notes where the
section sits when it first reads the evidence, keeps none of it, and decodes that range alone when the
definition is read.

One definition of that file is marked `specialized`: `graphite:method-declaration@1`, the method declarations
a graph's metadata holds, one per declaration whether or not a call site names the method. Its key is the
declaring class, the name and the descriptor, an opaque string in the producer's own grammar (a JVM method
descriptor for bytecode) rendered from the parameter and return types the graph recorded, so it tells a
bridge from its covariant override and `byte[]` from `byte[][]` exactly where the graph recorded them apart.
The definition is read by a pattern, `MATCH (m:Method)`, one declaration at a time, which is how both engines
already enumerated methods; `elementId(m)` is the key. What the pattern lists of a declaration is the
`method` line of `backend/storage/schema/projection.txt`, which names the definition and may read only its
roles, and the generator holds each role to the shape both engines read (a retyped or re-keyed role does not
generate). This changes no query's answer. It is not an inventory: `facts('graphite', 'method-declaration',
1)` is an error that says the family is unavailable through `facts()` and names the pattern, not `ABSENT`; a
stored family cannot take the identity, and nothing stored can depend on or refer to it. Reading method
declarations as a generic fact family stays open until `facts()` can enumerate without building a whole list.

`graphite:synthetic-identity@1` is the metadata's synthetic identity section, which until it existed only the
JVM reader could read: one record per fingerprinted member, the member key as stored and the 128-bit
fingerprint as 32 lower-case hexadecimal digits, as `Graph.syntheticIdentity` answers. The section's layout
and the writer are unchanged. The Rust reader keeps the section's entries as the file holds them (20 bytes
each) and decodes them only when the definition is read.

One definition of that file is marked `stored`: `graphite:method-gap-enumeration@1`, the statement a producer
makes about its completeness evidence (`analysis-completeness.md`, "What the producer states"). It is a family
of the inventory, written by the save, so **a graph the JVM frontend builds from bytecode now holds an
inventory and its `graph.metadata` is format 4**: releases up to 2.19.0 refuse such a graph by name
(`unsupported format version 4 in graph.metadata`, `Unsupported GraphStore format version 4`) instead of
opening it without the statement. A graph that makes no statement (an import, a build without a method of an
analysed class, any graph saved before) keeps the format it had. The record names the evidence it is about by
the SHA-256 trailer of `graph.completeness`, which the save writes first and then binds in
`forward.properties`:

- A save writes the record for the evidence it writes. A graph loaded and saved again gets a record naming the
  new file's trailer, never the one it was loaded with.
- A read never rewrites the inventory. A statement whose evidence the graph no longer binds (the sidecar is
  gone, or is another save's) stays in the bytes, is left out of what `facts()` answers (`ABSENT`), and makes
  the graph one that cannot be saved again: carrying the statement would assert what no longer holds, and
  dropping it would lose it silently.
- The statement is answered only after the evidence it names has been read and its digest verified, the same
  read the first status question does. Evidence whose payload no longer hashes authorizes nothing, though its
  trailer still spells the binding. Loading a graph reads none of this.

`facts(namespace, name, version)` reads a definition in both Cypher engines. It returns one map per selected
graph, in selection order: `{graphId, coverage, records}`, where `coverage` is `COMPLETE` (the producer claimed
the records are every fact of the definition in its input), `UNKNOWN` (no claim) or `ABSENT` (the graph does not
hold the definition), and `records` is a list of maps from role name to value. A node reference is a node of the
map's own graph. Two selected graphs that hold one identity, or an identity it depends on, with different
definitions are refused when read together. The function is provisional: it is not part of a declared projection
revision, and it adds no row, label, key or edge to any other query.

#### Record references (contract version 2)

A role of type `FACT_TYPE_RECORD_REF` refers to a record of another definition of the same graph, which the
role names as its `target`, by the values of the target's key roles. The role's family depends on the target,
the target has a key, and a reference role is not itself a key.

- **Version.** An inventory that holds a reference declares contract version `2`; every other inventory is
  written as version `1`, byte for byte as before, and both versions are read. A version-1 inventory that
  declares a reference role or holds a reference value is refused, as is any version other than `1` and `2`.
  A reader that predates version 2 refuses a version-2 inventory when it first selects a stored fact, the
  JVM reader by its version (`Fact contract version 2 is not 1`) and the Rust reader by the field it does not
  know (`FactRole carries fields the fact contract does not define`), instead of reading records whose
  references it would drop; its ordinary queries, which read no fact, answer as before.
- **Stored references resolve.** The target of a stored reference role is another family of the same
  inventory, never one a reader only derives: each reference holds a key of the target's key role types, in
  role order, that one of the target's records has. A reference to a record that is not there, a key of
  another arity or type, a null key member, and a reference in a free value (`FACT_TYPE_VALUE`, or inside a
  list or map of one) are refused when the inventory is checked.
- **Missing and null.** An optional reference role that is not repeated may be missing from a record or hold
  null. Both refer to nothing, no key is looked up, and each is read as written: a missing role is no key of
  the record's map, a null one is a key whose value is null. A required reference role, and every element of
  a repeated one, is a reference that resolves.
- **Derived references.** A derived definition's reference is emitted by the reader that derives it, after
  it found the record it names in the same graph. `graphite:duplicate-class@1.class_origin` is the one such
  role; it is always omitted, never null, when the evidence does not bind the two records.
- **Projection.** `facts()` reads a reference as `{target: {namespace, name, version}, key: {<key role>:
  value, ...}}`, and a repeated role as a list of them. A node in a key belongs to the map's own graph.

#### Joining fact records

Use `factKey(record)` on the target and `factKey(reference.key)` on the reference's **whole key map**.
For a repeated reference, unwind it first. Keep the graph IDs alongside the keys and compare them explicitly.
For example, migrate `o.class = d.class_origin.key.class` to the following join.

```cypher
UNWIND facts('graphite', 'duplicate-class', 1) AS g UNWIND g.records AS d
UNWIND facts('graphite', 'class-origin', 1) AS og UNWIND og.records AS o
WITH g.graphId AS source, og.graphId AS target, d.class AS name, o.origin AS origin,
     factKey(d.class_origin.key) AS wanted, factKey(o) AS candidate
WHERE source = target AND wanted = candidate
RETURN name, origin
```

Compute both keys **before** projecting individual fields, reconstructing maps, using `DISTINCT`, or
grouping. Pass the returned lists through aliases, equality, deduplication and grouping as ordinary Cypher
values. Existing role projections keep their original shapes and numeric comparisons. For example, both
Int32(1) and Int64(1) still compare equal to `1`. A scalar comparison can therefore join extra records,
and deduplicating the scalars first can discard the intended target. Previously saved graphs need no rewrite.

`factKey` accepts one argument. Null (including a missing optional link) and records of unkeyed families
return null. Other inputs, including a scalar, the outer reference object and a user-built map, are errors.
A key identifies a record within one graph. Only node members encode the graph ID, so the same non-node
key can occur in several graphs.

The result is a flat list of string tokens beginning with `fk1`, namespace, family name and unsigned
decimal version. Each key role contributes its name followed by a tagged value in definition order.
Each string occupies one token, including empty strings. There is no delimiter escaping.

| Tag | Following tokens |
| --- | --- |
| `i32`, `i64` | Signed decimal integer |
| `f32`, `f64` | Raw IEEE bits as 8 or 16 lowercase hex digits, preserving zero signs and NaN payloads |
| `bool`, `str` | `true` or `false`, or the original string, respectively |
| `enum` | Enum class and name |
| `node` | Graph ID and unsigned decimal graph-local node ID |
| `list` | Decimal count followed by each tagged value in order |
| `map` | Decimal count followed by each entry name and tagged value in stored order |
| `null` | No payload. Only nested nulls can occur in a key |

#### Other saved graph files

Current builds always write `graph.resources`, including a valid zero-entry store when no supported text resources
exist. Its absence therefore identifies a graph produced without resource persistence (for example by a legacy CLI),
not an empty resource set. Other graph APIs remain available, while resource HTTP endpoints return `409` with an
instruction to rebuild the graph using the current CLI.

`graph.branchdefs` is an independent version `1` sidecar written after `graph.metadata`. Its preamble is the
header, the payload length and the payload's SHA-256; `graph.metadata` contains a trailer (`GRX` magic, version
`1`, the same SHA-256) that binds the two files. The payload lists, for every branch scope in metadata order, the
writes on each side to locals that have a constant definition on some branch side (a side's writes are those
reached only through that side: a write both sides reach, such as one after the merge point, at a loop exit or
at the shared target of a branch with an empty `then`, belongs to neither), as
`[stmtOrdinal, localNodeId, constantNodeId]` triples with `-1` for a write whose value is not a constant
(`int32 scopeCount`, then per scope `int32 trueCount`, the true triples, `int32 falseCount`, the false triples),
followed by a table of every write of each such local (`int32 localCount`, then per local `int32 localNodeId`,
`int32 count`, the triples). Node ids are raw ints, not string table indices. The table exists because
persistence collapses repeated arcs between the same nodes, so a local's definition multiset can no longer be
read off its ASSIGN edges after a save, and because a surviving non-constant write must be visible to block
folding.

The trailer is what makes a stale sidecar detectable: the graph files encode neither statement ordinals nor
side attribution, so two graphs can persist byte-identically while the sidecar differs. A writer that predates
the sidecar re-saves `graph.metadata` without the trailer, and a current writer re-saves it with a new digest;
either way the old `graph.branchdefs` no longer matches and is never attached. Readers that predate the trailer
stop after the last metadata section and never see it. The Rust reader skips the GRX and GRS
sections to reach the ordinal binding, without interpreting branch-definition semantics.
On the JVM, the sidecar is read lazily on the first branch-scope access: the preamble is validated
(header, budget, exact payload length, digest equal to the trailer's) before the payload is read, and every count in the payload is checked against the remaining
bytes before an array is allocated. The decoded content is then checked against the persisted nodes and the
writer's invariants: the local table may not have more entries than `graph.nodedata` counts nodes, every table
key must be a persisted `LocalVariable` node, every constant id must be `-1` or a persisted constant node (the
eager loader looks the tag up in its node map, the mapped loader reads the tag byte through the node offset
index; one lookup per table key and per distinct constant, not per triple), every ordinal must be non-negative
and strictly increasing within a side and within a table, no statement may appear on both sides of one scope,
every entry of a local's table must name that local, every side definition must appear in the table of its
local, and every table must belong to a local some side defines.
A loaded graph therefore never exposes a definition that points outside it, and `localDefinitionsFor` never
disagrees with the side definitions a consumer subtracts from it. The file is derived data: when it is missing, has a wrong magic or version,
does not match the trailer, or is corrupt in any of these ways, the loader logs one warning and returns every
branch scope with empty definition lists. The trailer and the sidecar are not part of the format version, so
the Rust backend ignores their branch-definition semantics.

`graph.metadata` may contain another optional section after the trailer: the synthetic identities (`GRS`
magic, version `1`), followed by the ordinal binding when present. It records, for every
compiler-numbered synthetic member of the loaded packages (a class or method with `ACC_SYNTHETIC`, or whose name carries a purely numeric ordinal: `Foo$1`, `Foo$bar$1`,
`lambda$run$0`, `run$lambda$0`, `access$000`, `Foo$$ExternalSyntheticLambda0`), a 128-bit fingerprint that does
not move when a sibling is inserted or removed: `int32 count`, then per entry the member key as a string table
index (the class name, or the method signature as `MethodDescriptor.signature` renders it) and 16 raw bytes.
The fingerprint hashes the member's kind, its name with the ordinals removed, its descriptor and modifiers, a
class's supertypes and fields, and a canonical rendering of every statement in its body (locals renumbered by
first appearance, no line numbers, branch and exception targets as statement indices) in which references to
other numbered members are replaced by their fingerprints; members that reference each other use each other's
stripped names, and members whose fingerprints still coincide are told apart by their order of appearance. The
section is written only when there is an identity to record, so a graph without synthetic members persists
byte-identically to one saved before the section existed. The loader reads the trailer and this section in
either order and stops at end of file or at the first header that is neither, so a file without the section
loads with an empty identity map; readers that predate the section stop at the trailer and never see it, and
the Rust reader ignores it like the trailer. Members with stable names have no entry: a consumer that needs a
build-independent key for a method of a synthetic class combines the class's fingerprint with the method's
own name.

### Edge Label Encoding (8-bit)

```
bits 0-2: edge family (0=DataFlow, 1=Call, 2=Type, 3=ControlFlow, 4=Resource)
bits 3-6: subkind ordinal or call flags
bit 7: reserved
```

## Pipeline

These save/load flows describe the JVM `GraphStore`; native loading builds CSR adjacency
eagerly and does not use the JVM backward-graph cache.

```
BUILD                       SAVE                                              LOAD
SootUpAdapter               GraphStore.save()                                 GraphStore.load()
  → DefaultGraph            1. Node string collection                         1. BVGraph.load                  ┐
                            2. Metadata + declaration strings + StringTable   2. StringTable.load (+ GTY03–05 SHA) ├ parallel
                            3. Forward adjacency + labels                     3. Labels + comparisons mmap
                            4. BVGraph.store                                  4. Mapped node indexes + nodedata
                            5. Labels + label prefix + comparisons write      5. Prepare lazy backward loader
                            6. Nodedata + node indexes write                  6. Read nodes + metadata
                            7. Metadata + declared type table write           7. Validate bound graph.types
                            8. Class overview + resource store write
```

### Save Flow

```mermaid
graph TD
    A[Graph in memory] --> B[1. Stream nodes]
    B --> B1[Collect maxNodeId + nodeCount]
    B --> B2[Collect unique node strings]
    B1 & B2 --> C["2. Collect metadata + declaration strings; build StringTable"]
    C --> D["3. Build forward adjacency + labels"]
    D --> D1["Pass 1: Count outdegree per node"]
    D --> D2["Pass 2: Fill sorted targets + encode labels"]
    D2 --> E["4. BVGraph.store(forward)"]
    E --> F[5. Write labels + label prefix + comparisons]
    F --> G["6. Write nodedata + nodeindex + mmap node indexes"]
    G --> H[7. Write metadata + trailer + synthetic identities + ordinal binding, branchdefs and ordinal sidecars]
    H --> T[Write or remove graph.types + forward.properties digest binding]
    C -->|"serialized SHA for nonempty declarations"| T
    T --> I[8. Write class overview + resource store]
```

### Load Flow

```mermaid
graph TD
    A[Graph directory] --> B[Parallel I/O]
    B --> B1["BVGraph.load(forward)"]
    B --> B2["StringTable.load<br/>GTY03–05: capture complete serialized SHA"]
    B --> B3[Labels + comparisons mmap]
    B --> B4[Mmap node offset/type indexes]
    B1 --> C[Build cumulative outdegree]
    B1 --> D[Prepare backward loader]
    D --> D1["If backward.* exists: BVGraph.load(backward)"]
    D --> D2[First incoming without backward: count indegree]
    D2 --> D3[Fill predecessor arrays + sort]
    D3 --> D4["BVGraph.store(backward.*) + reload compressed graph"]
    B2 --> E[Read nodes]
    E -->|Eager| E1[Deserialize all to heap]
    E -->|Mapped| E2[mmap nodedata file]
    B2 --> F[Read metadata; branchdefs on first branch-scope access]
    F --> T[Read and validate graph.types when bound in forward.properties]
    B2 -->|"string table; verified digest required for GTY03–05"| T
    C & D & B3 & B4 & E & F & T --> G[Construct Graph]
```

### Load Modes

| Mode | Behavior | Threshold | Heap |
|------|----------|-----------|------|
| EAGER | All nodes deserialized to heap | < 1M nodes | Highest |
| MAPPED | Node data and mapped node indexes memory-mapped (OS page cache) | >= 1M nodes | Off-heap for node records, node offset lookup, and node type lookup |

## Performance

### Constraints

Every optimization must satisfy both simultaneously — trading one for the other is rejected.

| Constraint | Target | Measured by |
|------------|--------|-------------|
| **Time** | Minimize build + save + load | JMH SingleShotTime, same-session back-to-back |
| **Peak memory** | <= 4 GB for 10M nodes | `-Xmx4g`, no OOM |

### Methodology

1. **Measure** — phase breakdown to find the bottleneck
2. **Hypothesize** — target the dominant phase
3. **Validate** — same machine, same session, both metrics must hold
4. **Reject** if either metric regresses

### Benchmark Suites

Use both micro and end-to-end benchmarks. A change is not accepted based on synthetic numbers alone.

| Suite | Scope | Command |
|------|-------|---------|
| `SavePhaseBreakdownBenchmark` | Isolate save phases | `./gradlew :webgraph:jmh -Pjmh.filter=SavePhaseBreakdownBenchmark` |
| `GraphBuildPersistBenchmark` | Synthetic 10M save/load guardrail | `./gradlew :webgraph:jmh -Pjmh.filter=GraphBuildPersistBenchmark` |
| `GraphEndToEndBenchmark` | Real JAR `build -> save -> load -> query` | `./gradlew :webgraph:jmh -Pjmh.filter=GraphEndToEndBenchmark` |
| `GraphBenchmark` | Persisted-graph load/query comparisons | `./gradlew :webgraph:jmh -Pjmh.filter='(Android|LargeCorpus).*(Load|Query)Benchmark'` |

`GraphEndToEndBenchmark` and the load/query benchmarks auto-discover fixture JARs from the Gradle
cache. Explicit `-Dandroid.jar.path`, `-Dtika.jar.path`, `-Dhive.jar.path`, and
`-Dkotlin.compiler.jar.path` values take precedence over auto-discovery; persisted graph overrides
use the corresponding `.graph.path` properties and are forwarded to the forked JMH process. A
persisted override must have the exact node count of its named corpus, preventing mislabeled runs.
Gradle validates all configured graph overrides before starting any JMH fork, so an invalid override
fails the documented command instead of producing a partial result table.

The committed fixture fingerprints, 4 GiB performance gates, and initial measurements are documented in [large-corpus-performance-baseline.md](large-corpus-performance-baseline.md).

### Results Summary

| Version / PR | What | Synthetic save (10M, 4g) | Production (4.1M) | |
|--------------|------|--------------------------|-------------------|-|
| [#53](https://github.com/johnsonlee/graphite/pull/53) | Baseline (flat arrays for load) | 84s | real 15m57s | |
| [#55](https://github.com/johnsonlee/graphite/pull/55) | Flat single-file format | no change | — | :x: closed |
| [#56](https://github.com/johnsonlee/graphite/pull/56) | Inline nodeindex | **16s (-81%)** | **real 8m31s (-47%)** | :white_check_mark: |
| [#61](https://github.com/johnsonlee/graphite/pull/61) | Merge passes (4→2) | **9s (-44%)** | — | :white_check_mark: |
| [#62](https://github.com/johnsonlee/graphite/pull/62) | Parallelize step 3 | 3.8s (-59% synthetic) | real unchanged, sys +35% | :x: reverted |
| [#65](https://github.com/johnsonlee/graphite/pull/65) | Buffer MmapGraphBuilder I/O | — | **real 5m43s (-33%), sys -44%** | :white_check_mark: |
| [#66](https://github.com/johnsonlee/graphite/pull/66) | MmapGraph reads via mmap | — | **real 4m04s (-29%), sys -43%** | :white_check_mark: |
| [#67](https://github.com/johnsonlee/graphite/pull/67) | FastArchiveAnalysisInputLocation | — | real 9m41s (+138%), user +76% | :x: reverted |
| `1.1.0` | Current release, same production benchmark | — | **real 1m58s, user 2m18s, sys 0m48s** | :white_check_mark: |

Compared with the historical best published numbers, `1.1.0` improves:

| Metric | Historical best | `1.1.0` | Change |
|--------|-----------------|---------|--------|
| real | 4m04s ([#66](https://github.com/johnsonlee/graphite/pull/66)) | **1m58s** | **-2m06s (-51.6%)** |
| user | 8m00s ([#65](https://github.com/johnsonlee/graphite/pull/65)) | **2m18s** | **-5m42s (-71.3%)** |
| sys | 2m46s ([#65](https://github.com/johnsonlee/graphite/pull/65)) | **0m48s** | **-1m58s (-71.1%)** |

### How Each Bottleneck Was Found and Fixed

**PR #53 → #56: "BVGraph must be the bottleneck" — wrong**

Assumption: BVGraph compression (step 4) dominates save. PR #55 built a flat format to skip BVGraph.

Reality: `SavePhaseBreakdownBenchmark` showed `buildNodeIndex` re-scan (step 6) was **92%** of save. BVGraph was **2%**. PR #55 closed — flat and compressed had identical times.

Fix (PR #56): write nodedata + nodeindex simultaneously via `CountingOutputStream`. `writeNode()` returns the tag byte. Zero re-scan, zero intermediate collections.

| | Step 6 time | Total save |
|--|------------|------------|
| Before | 69,895 ms (92%) | 84s |
| PR #56 | 0 ms (inline) | **16s** |

Production impact: sys dropped **79%** (24m → 5m) — the re-scan via `RandomAccessFile.seek()` was pure syscall overhead.

**PR #56 → #61: 4 passes over `outgoing()` → 2**

With step 6 eliminated, step 3 (`graph.outgoing()` iteration) became the bottleneck. Two separate methods each iterated all edges twice.

Fix (PR #61): merge into single `buildForwardData` with 2 passes.

| | Save (same-session, 4g) |
|--|------------------------|
| PR #56 | 15,132 ms |
| PR #61 | **9,090 ms (-40%)** |

**PR #61 → #62: sequential → parallel (reverted)**

Each node in step 3 is independent — `outgoing()` is read-only, array writes are non-overlapping. Only shared state is `comparisonMap` (switched to `ConcurrentHashMap`).

Fix (PR #62): `ForkJoinPool` parallelism for both passes.

| Threads | Save (ms) | vs 1 thread |
|---------|-----------|-------------|
| 1 | 9,257 | — |
| 2 | 6,100 | -34% |
| 4 | 4,927 | -47% |
| 8 | 3,794 | -59% |

Synthetic results looked promising, but production measurement (rc8, 4.1M nodes) showed real time unchanged and sys time +35% from ForkJoinPool thread management overhead. Reverted to sequential 2-pass structure from PR #61.

**PR #62 → #65: unbuffered RAF → buffered streams**

async-profiler flame graph on production showed `MmapGraphBuilder.addEdge → RandomAccessFile.write` as a major hotspot. Default `MmapGraphBuilder` wrote every node and edge directly to `RandomAccessFile` — millions of syscalls.

Fix (PR #65): wrap with `.buffered()`. Two lines changed.

| Metric | PR #56+#61 | PR #65 | Change |
|--------|-----------|--------|--------|
| real | 8m31s | **5m43s** | **-33%** |
| user | 8m32s | 8m | -6% |
| sys | 4m56s | **2m46s** | **-44%** |

user unchanged (same CPU work), sys halved (buffered writes consolidated millions of syscalls), real dropped because main thread no longer blocked on I/O.

### Rejected Approaches

| Approach | Outcome | Why rejected |
|----------|---------|-------------|
| Flat single-file format ([#55](https://github.com/johnsonlee/graphite/pull/55)) | :x: Same save time | Bottleneck was re-scan, not BVGraph |
| Precomputed SortedAdjacency | :x: OOM @4g | +200 MB permanent heap |
| Lazy SortedAdjacency | :x: OOM @4g | Delays but doesn't reduce allocation |
| MmapGraph + disk adjacency | :x: 100s @6g | 10M random seeks for deserialization |
| BVGraph thread tuning (1-4) | :x: < 1% change | Algorithm-bound (serial dependency) |
| ForkJoinPool parallelism for step 3 ([#62](https://github.com/johnsonlee/graphite/pull/62)) | :x: real unchanged, sys +35% | Production: ForkJoinPool overhead outweighed parallel gains; synthetic benchmarks overstated benefit |

### Production Phase Breakdown (rc8, PR #56 + #61, 4.1M nodes)

| Step | Phase | Time | % |
|------|-------|------|---|
| 1 | String collection | 16,703 ms | 13% |
| 2 | Metadata + StringTable | 32,950 ms | **26%** |
| **3** | **Forward adjacency + labels** | **56,772 ms** | **45%** |
| 4 | BVGraph.store | 858 ms | 1% |
| 5 | Labels + comparisons | 102 ms | 0% |
| 6 | Nodedata + nodeindex | 17,815 ms | 14% |
| 7 | Metadata write | 282 ms | 0% |
| | **Save total** | **125s** | |

Synthetic benchmarks (IntConstant) understate steps 1/2/6 because production uses complex CallSiteNode with MethodDescriptor strings.

### Next Targets

| Target | Phase | Approach |
|--------|-------|----------|
| Build time | BUILD | Reduce SootUp body-walk overhead, or bypass it with an ASM-first persisted builder for the subset of graph semantics that can be emitted directly |
| String + metadata (50s, 40% of save) | Steps 1+2 | Pre-collect at build time, or merge with step 3 |
| Nodedata write (18s, 14% of save) | Step 6 | Optimize MethodDescriptor serialization |

### Key Lesson

Adding precomputed caches to reduce time tends to increase memory — violating the constraint. The path that works: **eliminate redundant work** (fewer passes, no re-scans). Both metrics improve simultaneously. Parallelism that shows gains in synthetic benchmarks can regress in production due to thread management overhead.

## Optimization Attempt Log

The chronological record of each WebGraph optimization attempt now lives in [webgraph-optimization-attempts.md](webgraph-optimization-attempts.md).

## The node record's definition

The layout of a `graph.nodedata` record is stated once, in
`backend/storage/schema/node-records.txt`: the tag and name of every node kind, its fields in
order and the encoding of each, plus golden records against a fixed string table (one per
kind, and variants that reach every tagged value and both cases of every optional field).
Every codec of the record is generated from that file by `backend/storage/schema/generate.py`
and checked in: the JVM writer, reader and string collection (`GeneratedNodeRecords.kt`), the
build spill (`GeneratedNodeSpill.kt`), the Rust reader, tags and fixed-offset string fields
(`schema_generated.rs`) and the JSON importer's writer (`interchange_generated.rs`).
`graph-files.txt` beside it generates the required-file list of both languages.

To add a field:

1. add `name:encoding` to the kind's line in `node-records.txt` (and a golden record that holds
   it);
2. run `python3 backend/storage/schema/generate.py`;
3. give the field to the models the compilers then name: the Kotlin node class, Rust's
   `NodeKind`, and `InputNode` if the JSON interchange carries the kind. A model property whose
   name is not the schema's (camelCase in Kotlin, the same name in Rust) is one line in
   `bindings.kotlin.txt` or `bindings.rust.txt`.

No codec is edited. CI fails when a generated file is not what the generator writes
(`test_generate.py`), and both test suites still read each golden record by the schema alone,
with interpreters of their own, and compare its fields, by name, type and value, to the node
they spell out (`NodeRecordSchemaTest`, `node_schema_tests.rs`), so the generated codecs and
the schema line itself are checked rather than trusted. A field a node carries that the record
leaves to a sidecar is a `carried` line: the build spill keeps it, and `graph.nodedata`'s
reader takes it from the expression its `sidecar` binding names.
If the bytes of the node record itself must change, update the node-specific
`NodeSerializer.FORMAT_VERSION` and the supported node versions in Rust. Keep reading
earlier records. For independent additions, use the section mechanism above.
