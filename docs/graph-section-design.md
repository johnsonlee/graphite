# How Graphite evolves stored fields and graph sections

[简体中文](graph-section-design.zh.md) · [Storage layout](webgraph-storage.md) · [PR #302](https://github.com/johnsonlee/graphite/pull/302)

**Implemented on the #302 branch.** Rust and the JVM share a field directory inside
`graph.nodedata`. A new optional field can extend a node, edge, metadata record, type
or index without a new file, ZIP member or change to the record offsets. Readers that
understand this directory can skip later optional fields. The first use of the
directory needs a capability check. The [merge criteria](#6-merge-criteria) still
apply to the exact revision under test.

Once a graph uses the directory, **adding another optional field needs a new
field ID and no version bump**. The [incremental save test](../frontend/jvm/webgraph/src/test/kotlin/io/johnsonlee/graphite/webgraph/GraphFieldInteropTest.kt)
starts with one field and adds five more, one per save. The storage format stays
at 3, the node section at 2, and the node header and file set stay fixed. Each
step compares the core bytes and node offsets with an ordinary save of the
same graph. Changing how a graph is loaded can itself change the record order
on save. Readers that predate the directory cannot read the marked file.

## 1. What stays fixed

In a `CallSite` record, the receiver ID follows the line number. Inserting a source
column of 7 there would make a positional reader use node 7 as the receiver.
Instead, both readers use the original [record codec](../backend/storage/schema/node-records.txt)
and look up the extra value by node ID only when requested. Missing, zero and a
negative signed value are distinct. Old graphs have no column values. Recovering
information the original analysis never saved requires the input and a new analysis.

The [allocation ledger](../backend/storage/schema/field-ids.txt) gives each persisted
field a permanent address `(family, kind, field)`. IDs describe the native layouts
even where no ID is written next to a value. The existing reader still uses the
original offset, bit layout, nested codec or index. Ordinary reads avoid a per-record
schema lookup.

| Family | Kind namespace | Native layouts | Native fields | Registered extra columns |
| --- | --- | ---: | ---: | ---: |
| 1 Node | Node tag, including `CallSite` 12 | 17 | 76 | 2 |
| 2 Edge | [Edge family number](../backend/storage/schema/edge-labels.txt), e.g. `DataFlow` 0 | 5 | 22 | 0 |
| 3 Metadata | Record ID, e.g. graph metadata 0 | 28 | 114 | 0 |
| 4 Type | Record ID, e.g. declared type 0 | 8 | 33 | 0 |
| 5 Index | Record ID, e.g. node index entry 0 | 16 | 62 | 0 |
| **Total** | | **74** | **307** | **2** |

The two registrations are `(1,12,65536)` for `column` and `(1,12,65537)` for
`endColumn`. Both use wire 1. Producers supply values explicitly. The storage API
does not infer source positions or expose new Cypher properties. Examples for the
other four families exercise forward compatibility with unregistered keys. Their
sample values have no assigned product semantics.

The first producer is the Web frontend. Run
`graphite build --lang js --call-site-columns app.js -o calls.graphite` to
record the start of each call expression in the emitted JavaScript. The frontend
sends `callSiteColumns` pairs of CallSite node ID and one-based UTF-16 column.
In `/*😀*/ f(); f();` the calls start at columns 8 and 13. Only `column`
(1, 12, 65536) is populated. The frontend leaves `endColumn` absent.

Without the flag the interchange and graph bytes stay unchanged for old readers.
Older readers reject graphs containing the field. Rust can read the archive
directly. For JVM field access, use `graphite unpack calls.graphite calls` and
open the directory with `GraphStore`. A rebuild refuses to overwrite an archive
containing fields, even with the flag enabled. Choose a new output path.

### Where to put a new field

| Change | Placement | Cost or constraint |
| --- | --- | --- |
| Read existing fields together, follow adjacency or seek by offset | Keep the positional core, compressed lists and native indexes | Existing physical order and encodings stay fixed |
| Add an optional attribute or sparse fact to any family | Append a column under a fresh field ID | 64 bytes per entry plus its payload, one 24-byte footer for the file and one manifest digest attribute. Updating a value rewrites the file and its bindings |
| Add a large independently rebuilt or verified index | Reserve `graph.ext.<id>` for independently versioned payloads. Current APIs only read and preserve existing sections | A file, a sealed entry, a section declaration and ZIP alignment. Rebuilding it need not rewrite the node data |
| Change a fact on which existing answers depend | Require reader support before enabling the writer | Today's directory rejects every required field. A mandatory feature needs an explicit decoder and a safe failure path for older readers |
| Change the core record order or the envelope itself | Design a compatible decoder or a version transition for that layer | A permanent field ID cannot make a positional decoder understand different bytes |

Dense data can cost more as sparse key/value pairs than in a native record. The
directory also couples field updates to the node file's lifetime. Independent
caches and the existing identity files retain their own validation and rebuild
rules. In particular `graph.strings.identity` covers the dictionary, while
`graph.callsite-string-content.identity` also covers call-site content. A stale
index can share the same dictionary size.

A historical size check on 32 public graphs from the main writer counted 13–26
entries per STORED archive. Headers, directories and padding occupied 1,795,367 of
338,016,724 bytes (0.53%) overall and 65,389 of 108,760 bytes (60.1%) for ReSwift.
These totals cover all entries. They measure neither removable space nor latency.

## 2. How a reader selects a layout

Keep the four version decisions separate.

| Layer | On-disk rule |
| --- | --- |
| Physical container | A graph directory or a STORED `.graphite` ZIP. The packer aligns payloads to 4096 bytes. Offsets inside `graph.nodedata` are relative to its first byte |
| Sealed `graph.manifest` | `graphite-graph 1` is the manifest grammar. Writers choose `@storage-format 1` for plain graphs, 2 for `graph.parallel` alone, 3 when fields or optional sections are present, including alongside parallel edges |
| Native section | `required 1` uses the file's original header. Only `graph.nodedata` with fields uses `required 2`. Metadata and parallel edges keep `required 1` |
| Record and field | Low seven bits of the node version select the original record codec. The high bit `0x80` announces the directory. The footer identifies layout `GFX1`. Each entry names its own wire encoding |

For a v3 core the marked version byte is `0x83`, for v4 it is `0x84`. A field
writer must emit the marker, `required 2`, a sealed `@field-directory` and storage
format 3 together. An unmarked file never looks for magic at its tail. With no
columns, the writer emits no marker, directory or footer and keeps the original
node bytes. A file extension alone still uses storage format 3 with node codec 1.

A manifest with both capabilities could contain these lines. Other entries and the
final seal are abbreviated.

```text
graphite-graph 1
@producer graphite-jvm …
@storage-format 3
@section.graph.nodedata required 2
@section.graph.metadata required 1
@field-directory <sha256 of directory and footer>
@section.graph.ext.source-spans optional 2
…
<sha256>  <size>  graph.nodedata
<sha256>  <size>  graph.ext.source-spans
@seal <sha256>
```

Once declarations appear, every present native section needs its declaration.
Every extension has a unique sealed file and declaration. Extension IDs match
`[a-z][a-z0-9-]{0,62}`. Versions are canonical decimal integers in 1–2147483647.
The reader rejects missing entries, duplicates, case aliases, unsafe names and
links, undeclared extensions, unknown required sections and unsupported native
codecs. A legacy graph without declarations remains readable under its original
rules. Removing a seal cannot turn a marked file into a legacy graph.

## 3. Bytes, integrity and access costs

Both [Rust](../backend/storage/src/fields.rs) and the
[JVM](../frontend/jvm/webgraph/src/main/kotlin/io/johnsonlee/graphite/webgraph/GraphFieldDirectory.kt)
use big-endian integers. This example is the actual layout in both
[writer fixtures](../backend/storage/fixtures/fields-rust/graph.manifest).

```text
graph.nodedata (738 bytes)
0            8                     274             330                  714       738
| GRN 83, 11 | 11 original records | 6 payloads    | 6 × 64 B entries   | footer   |
             ^ original offsets    ^ coreEnd       ^ directoryStart     ^ GFX1
                                   | 56 bytes      |<----- @field-directory ----->|
|<----------------- sealed graph.nodedata entry covers every byte ---------------->|
```

The footer ends the file. It contains the four ASCII bytes `GFX1`, a `u32` entry
count in 1–65535, `u64 coreEnd` and `u64 directoryStart`. Require
`8 ≤ coreEnd ≤ directoryStart` and `directoryStart + 64 × count + 24 = file size`.
Validate arithmetic before slicing. All offsets, lengths and sparse row keys fit
a nonnegative signed 64-bit value and the reader's address space.

| Entry offset | Width | Meaning |
| ---: | ---: | --- |
| 0 | 1 | Family 1–5 |
| 1 | 1 | Wire 1–255. Registered fields require their assigned wire |
| 2 | 1 | 0 optional, 1 required. No required codec is enabled. Reject all nonzero values |
| 3 | 1 | Reserved, zero |
| 4 | 4 | Kind 0–2147483647 |
| 8 | 4 | Field 65536–2147483647. Native fields reserve 1–65535. Zero is invalid |
| 12 | 4 | Reserved, zero |
| 16 | 8 | Absolute payload offset within `graph.nodedata` |
| 24 | 8 | Payload length in bytes. Empty columns are valid |
| 32 | 32 | Raw SHA-256 of this payload |

Keys increase strictly in tuple order. Payloads follow the same order, covering
`[coreEnd, directoryStart)` exactly. No gaps, overlaps, duplicate keys or unclaimed
bytes are legal. An empty column can share its starting offset with its successor.

- **Wire 1** stores a sorted sequence of 12-byte pairs, a nonnegative `i64` row key
  and a signed `i32` value. Reject partial rows, duplicate or decreasing keys. A
  node row must identify an existing node with the matching tag at its indexed
  core offset. Other families define row identity in their own schema. The generic
  reader checks ordering and bounds but cannot infer the meaning of an edge or
  type key. A future edge field must distinguish parallel relationships if needed.
- **Wire 2** holds opaque bytes. Unknown optional wires are also retained as bytes.
  Reading an opaque field as a sparse integer fails. A missing key or row returns
  `None` or `null`. An empty opaque column is present.

**Use persistent logical identities in both row keys and values.** Never embed file
offsets, transient string IDs, physical CSR or posting positions, or writer-specific
table slots in optional columns. The two writer fixtures have the same field
payloads but different node offsets, dictionaries and metadata. A writer can
preserve unknown bytes without being able to repair such references. Rebuild a
layout-dependent index as a separate section with verified bindings to its inputs.

```mermaid
flowchart TD
    A["Locate directory files or bounded ZIP entries"] --> B["Check seal, lengths and required capabilities"]
    B --> C{"Marker and field declarations agree?"}
    C -->|No| X["Refuse decoding"]
    C -->|All absent| D["Read original file headers and records"]
    C -->|All present| E["Validate footer, directory digest, keys, ranges and core offsets"]
    E --> F["Decode only the bounded core"]
    F --> G{"Use a column?"}
    G -->|No| H["No payload hash on ordinary load"]
    G -->|Yes| I["Verify column digest and validate sparse rows once"]
    I --> J["Reuse handle for binary search or raw bytes"]
    E -->|Invalid| X
```

The seal hashes all preceding manifest bytes. Its `@field-directory` value is the
64 lowercase hex digits of SHA-256 over the directory followed by the footer.
The ordinary field load validates the directory and scans node offsets for bounds.
Sequential reads, mapped reads and index reconstruction stop at `coreEnd`. This
work costs time proportional to column count and offset capacity even for unused
columns. A same-size payload mutation can surface only at first access unless full
verification is requested. `GRAPHITE_VERIFY_GRAPHS=1` enables verification on load.
Explicit verification, packing and preservation also check payloads. Digests detect
damage. They do not authenticate a producer.

The initial column lookup hashes its bytes and validates rows. Rust borrows mapped
ranges. The JVM maps a field in blocks of at most 192 MiB aligned to row boundaries.
The loaded graph caches the verified handle. A sparse point lookup then takes
`O(log rows)` comparisons without a per-row index or a repeated hash. The JVM's
existing mapped core and node-offset index still have their own buffer limits.
New columns supplied through the convenience builders are materialized in memory.

## 4. Evolution and publication

1. Assign a fresh key at the end of [field-ids.txt](../backend/storage/schema/field-ids.txt).
   Document the producer, row key, absence semantics and wire. A different type,
   row identity or meaning requires a new ID and explicit migration rules.
2. Run `python3 backend/storage/schema/generate.py`, then the same command with
   `--check` and `python3 backend/storage/schema/test_generate.py`. Commit the
   [Rust IDs](../backend/storage/src/field_ids.rs) and
   [Kotlin IDs](../frontend/jvm/webgraph/src/main/kotlin/io/johnsonlee/graphite/webgraph/GraphFieldIds.kt)
   together. Both readers and writers check registered wires. The checks pin the
   original allocation prefix and compare native node and edge definitions against
   the source schemas. Handwritten metadata, type and index codecs still require
   fixtures for layout agreement. Extend the protected prefix at publication.
3. To retire a column, keep its allocation and append `retire <family> <kind> <field>`.
   The generated constant becomes private. The wire check stays active and the
   old number and name remain reserved. Retirement does not delete stored values.
4. Use `GraphStore.saveWithFields` to add or replace columns. A replacement keeps
   the old wire. Plain JVM save preserves the unmentioned fields of a loaded graph.
   Keep its source unchanged until publication. `GraphStore.fieldKeys` and
   `GraphStore.field` expose keys and checked handles. Rust's `import_json_with_fields`
   creates a fresh output, and `GraphFields` exposes `field_keys` and `field`.
   There is no generic row remapping for a new analysis.
5. Finish the entire node file before computing dependent layout bindings, indexes
   and the final manifest. The new digest changes generation identity even if
   every node offset is unchanged. A JVM save stages the output, checks destination
   ownership and publishes the sealed graph. Existing opaque file sections must survive
   unchanged. A stale source or an unsafe rewrite fails before publication.
6. Rebuild to a new path when row IDs might change. Do not carry unowned data into
   that generation. Pack and unpack preserve the sealed bytes and reject unsafe
   destinations. Extraction publishes individual files. Verify in a fresh location
   before a directory-wide switch. Archive inspection and CRC checks alone cannot
   establish that a reader understands a graph.

## 5. Compatibility and rollback

The released compatibility baseline is v3. [#242](https://github.com/johnsonlee/graphite/pull/242)
introduced development v4 for class literals in nodes and fact inventories in
metadata, independently. The branch retains those decoders without introducing a
separate v4 migration policy. A graph can mix node v4, metadata v3 and parallel
relationships. The directory does not require a v4 core.

| Input | #302 reader | [main e5ac88c0](https://github.com/johnsonlee/graphite/tree/e5ac88c02b7850ba1b6bd5e4cf2c667b701e7694) | [v2.19.0](https://github.com/johnsonlee/graphite/tree/v2.19.0) |
| --- | --- | --- | --- |
| Shared native v3 | Read in place | Read in place | Read in place |
| Unmarked development v4 | Read in place | Read in place | Refuses the newer record header |
| Native-only section declarations under storage 1 or 2 | Use native headers | Ignores added attributes | Limited to its supported native encodings |
| Storage 3, optional file only | Preserve and verify on use | Refuses storage 3 | Predates negotiation. Cannot ensure preservation |
| Storage 3, marked node file | Read the core and any understood optional columns | Refuses storage 3 | Marked node version exceeds its supported range |
| Unknown required field or section | Refuse before queries | Refuses storage 3 | Keep out of deployments without negotiation |

Upgrade all readers and rewriters before enabling field production. Keep a copy
in the older readable format and retain source inputs for rollback. Never strip a
seal, clear a marker or relabel a file to force acceptance.

## 6. Merge criteria

**Evidence boundary.** The earlier sections-only run at `57f83079b` measured
14,107.070 ms to readiness on shared v3 real64 against 13,365.805 ms on main
(+741.265 ms) and 18,054.951 ms on v2.19.0 (−3,947.880 ms). That run predates the
directory. The regression against main needs a fresh comparison on the cumulative
candidate. The [experiment history](webgraph-optimization-attempts.md) and PR
track measurements separately from this protocol.

- Check the [JVM fixture](../backend/storage/fixtures/fields-jvm/graph.manifest)
  and [Rust fixture](../backend/storage/fixtures/fields-rust/graph.manifest)
  with both readers. [Rust interop tests](../cli/tests/field_interop.rs) cover
  directories, archives and the Web CLI example. Verify eager and mapped reads, resave, row 3's zero vs absent
  end column, unknown wire 99, and unchanged core answers and ZIP entry count.
  Corrupt a digest, marker, key, range, required flag, sparse row and offset.
  Exercise stale generations, parallel edges, partial writes and recovery.
- Complete correctness and stability checks first. Single graphs serve correctness
  only. Keep CI, the regression gate, full-result checks and OOM checks. Daily
  screening measures HEAD and reports misses in the matching main and stable cache.
- For formal acceptance pin the exact candidate, current main and the latest release
  by GitHub publication time excluding drafts and prereleases. Record all SHAs and
  the tag. Use a single fresh session with the six interleaved permutations of all
  three builds and matched cache state, concurrency and consumption boundaries.
  Preserve the [73-case real64 protocol](../benchmark/README.md#timing-protocol).
  Record actual graph scope per case, a complete oracle pass, two warmups per
  case and 20 measured requests at four workers. Keep the 40 extra isolated
  requests for pressure p50 below 100 ms separate. Compute nearest-rank request
  p50 and p95 per case per block through complete response consumption, then
  weight blocks equally. Retain raw samples, failures, paired ranges and absolute
  changes against both baselines. Report readiness and startup through the first
  complete pass separately.
- Measure ordinary graphs, ignored fields and actual field reads separately. For a
  baseline unable to open the format, record the refusal, mark only that comparison
  unsupported and continue shared workloads against both baselines. Keep build
  through usable save, load through readiness and fully consumed query latency
  separate. Enforce the independent 5% limits for total CPU and peak process RSS
  per affected workload, JAR heap ≤4 GiB and APK heap ≤8 GiB. Follow the full
  [project constraints](../AGENTS.md#performance-regression-tradeoffs) and
  [verification rules](../CONVENTIONS.md#verification-and-benchmarks).
