# Design review for independently versioned graph sections

[简体中文](graph-section-design.zh.md) · [Storage layout](webgraph-storage.md) · [PR #302](https://github.com/johnsonlee/graphite/pull/302)

**Proposed contract.** The baselines are [main at e5ac88c0](https://github.com/johnsonlee/graphite/tree/e5ac88c02b7850ba1b6bd5e4cf2c667b701e7694)
and [v2.19.0](https://github.com/johnsonlee/graphite/tree/v2.19.0). The PR tracks implementation
and evidence separately from this design.

**The released compatibility baseline is v3.** [#242](https://github.com/johnsonlee/graphite/pull/242)
introduced v4 records for class literals and fact inventories after v2.19.0. These are
development artifacts. Reusing the existing decoder protects working graphs and exercises
current features. It creates no separate migration tool or permanent v4 compatibility
commitment. The table below separates released compatibility from development regressions.

## 1. Problem

One graph can contain v4 nodes, v3 metadata and several relationships between the same
endpoints. The node codec determines how to interpret class literals. The metadata codec
determines how to read an analysis inventory. Extra relationships live in `graph.parallel`.
A single label such as “v4 graph” cannot tell a reader which capabilities it needs.

Consider adding a reconstructible source-location index, later compressing it and then
adding per-language statistics. All three changes should leave existing node records, edges
and mapped offsets alone. If the index is absent the original query path must return
identical answers. A structure whose absence loses an edge is required. A reader that
cannot interpret it must fail before returning any results.

Existing v3 and v4 files remain readable in place. Recovering facts absent from an old graph
still requires reanalysis of the input. This proposal leaves Cypher semantics, Graph IR,
node tags and the runtime graph model unchanged.

## 2. Decisions and costs

| Approach | Consequence | Decision |
| --- | --- | --- |
| Bump a global version for each change | Adding a disposable index excludes older readers from every record | Reserve global changes for incompatible envelope changes |
| Self-describing fields in every record | Easier field skipping at the cost of changing record offsets, decoding and the hot mmap path | Retain the existing native layouts |
| Unversioned side files | A reader cannot determine whether a file is essential or belongs to this generation | Bind identity, version and content to one sealed inventory |
| Independently versioned sections | One extra attribute per section. Opening a directory checks file names and lengths. Accessing a payload costs a digest check | Reuse the graph manifest and ZIP directory |

### Three layers

| Layer | Responsibility | When it changes |
| --- | --- | --- |
| Physical layout | A directory or STORED ZIP holding the same files. The packer aligns payloads to 4096 bytes | Changes to locating or extracting bytes |
| Manifest | Format 1 for ordinary files, 2 for parallel relationships, 3 for extension negotiation | Use 3 on the first extension-bearing graph. Keep 3 when adding sections or revising their codecs |
| Section and record | Local codec versions. Native codec 1 delegates to the existing v3/v4 file header | Change the affected codec and retain a decoder for each supported previous version |

This does not freeze the manifest language or the internal layout of a native record forever.
Adding an independent structure no longer requires changing the global version constant.

### Where to put a new field

**Group fields by how they are read and updated.** Adding an end line and column to a
source-location index should keep both fields in that index. Keep its version for a
compatible addition. Change only the index version for an incompatible encoding.
A field alone should require no new file, ZIP member or manifest format.

| Data | Placement | Tradeoff |
| --- | --- | --- |
| Related record fields or sparse facts | Prefer an existing extensible record or fact inventory | Define absence and preserve the meaning of old fields |
| Small fields produced and consumed together | Use tagged, bounded records inside the owning section | One file and one alignment boundary per group. A change rewrites the group |
| Large indexes or independently accessed columns | Separate files when mapping, rebuilding or verification needs isolation, as for `graph.nodeindex` and `graph.callsite-string-index` | Avoid reading or rewriting unrelated large blocks |
| Facts that affect answers | Protect them with required capabilities, as for `graph.parallel` | A reader must never skip a relationship as if it were a cache |

**Scope.** #302 maps each `graph.ext.<id>` to one file, which can hold a family of fields.
Existing files keep their layout. A generic subrecord directory remains a follow-up.
Two candidates for a shared block are `graph.strings.identity` and
`graph.callsite-string-content.identity`. Each is 32 bytes. The first identifies the
ordered dictionary. The second also binds call sites, node offsets and string references.
Keep both semantic checks and both legacy read paths. A legacy reader can skip the content
check when the identity is missing. Test a stale index with the same dictionary size and
different call sites before moving any identity. Independently invalidated caches
need their own lifetime even when they are small.

A shared block would need checks for duplicate tags, out-of-bounds ranges, integer
overflow and overlap. Preserve unknown optional records byte for byte or refuse an unsafe
rewrite. Never hide a required field inside a skippable section. Before changing existing
layouts, test that adding a field leaves the archive entry count unchanged and compare
loading, query p50/p95, construction through save, CPU and RSS on real multi-graph workloads.

**Size check.** We packed 32 public sample graphs from the main writer with the same
STORED packer. Subtract the sum of entry sizes from archive length to count headers,
directories and padding. Each archive had 13 to 26 entries. The total overhead was
1,795,367 of 338,016,724 bytes (0.53%). The smallest archive, ReSwift, used 65,389 of
108,760 bytes (60.1%) for this purpose. This includes all entries. Only part could be
saved by grouping the two identities. Rust shares a mapping across the whole archive.
Loose directories open files individually. These size observations make no latency claim.

### Proposed evolution of existing node records

**Only a standalone layout experiment exists.** Production readers still decode
[CallSite](../backend/storage/schema/node-records.txt) positionally. Inserting column 7
after the line would make older decoders read 7 as a receiver ID. A manifest declaration
alone cannot prevent this misalignment inside a record.

Negotiate the layout once. Give unaware readers an explicit reject condition in the node
header. Aware readers must check that it agrees with a sealed capability declaration.
Retain the existing paths for v3 and development v4. Never guess whether a legacy file
has extensions by searching its tail for a marker.

```text
graph.nodedata
[header][existing records][sparse column][sparse endColumn][field directory][fixed footer]
```

1. Keep the original record positions. The footer provides a core boundary, a directory
   range and integrity information. The directory maps a kind and permanent field ID to
   an encoding, requirement, range and digest. Key sparse values by node ID and distinguish
   absence from zero. Existing fields still use their original offsets.
2. Once a reader knows the directory, it skips unknown optional columns and preserves them
   exactly on a same-generation rewrite. Reject unknown required semantics before queries.
   Never recycle an ID. Incompatible changes in meaning or type require a new ID and
   migration rules. Refuse unsafe rebinding when node IDs change.
3. Bound sequential reads, mapped reads and index reconstruction to the core. Map large
   columns in ranges so a JVM buffer need not span more than 2 GiB. Finalize the file
   before computing its digest and generating dependent evidence, indexes and seals.
   Unchanged core offsets still produce a new graph identity.
4. Let a first-generation reader edit only `column` in a second-generation file. Require
   the next reader to recover `endColumn` exactly. Preserve old answers, entry names and
   counts. Test absence in old files, corruption, duplicate IDs, overlaps and invalid
   ranges. Require both native implementations, both physical representations and real
   multi-graph acceptance before shipping.

## 3. Read path

A file in a directory starts at offset zero. A packed payload uses its verified local header
and central directory range. Each section reuses the sealed entry's length and digest.

```mermaid
flowchart TD
    A["Directory or .graphite"] --> B["Locate files and check bounds"]
    B --> C{"Sealed graph.manifest?"}
    C -->|Legacy, no extensions| D["Read existing file headers"]
    C -->|Yes| E["Check seal, inventory, lengths and declarations"]
    E --> F{"All required codecs understood?"}
    F -->|No| G["Fail with the section name and version"]
    F -->|Yes| H["Map native records using the v3 or v4 decoder"]
    H --> I{"Does the operation use the optional section?"}
    I -->|No| J["Continue on the original query path"]
    I -->|Yes| K["Verify digest and check local version before use"]
```

The following excerpt omits the other required entries.

```text
graphite-graph 1
@producer graphite-jvm …
@storage-format 3
@section.graph.nodedata required 1
@section.graph.metadata required 1
@section.graph.ext.source-spans optional 2
…
<sha256>  <size>  graph.ext.source-spans
@seal <sha256>
```

- IDs match `[a-z][a-z0-9-]{0,62}`. A local version is a decimal integer from 1 to
  2147483647 without leading zeros. Reject duplicates and case aliases.
- Every declaration points to one sealed entry. The seal covers all preceding bytes.
  Once declarations appear, the node and metadata declarations are mandatory, as is the
  declaration for parallel relationships when present.
- Reject unknown required sections, unknown native codecs, missing files, unsafe extension
  names and links, overlap and out-of-range payloads. An unsealed extension cannot silently
  turn an incomplete directory into a legacy graph.
- The ordinary path checks existence and size for unused optional content. Verify its
  digest before access, on explicit verification and before republication. A same-length
  mutation may therefore surface on first use. Deployments requiring detection at startup
  should enable full verification. Checksums detect damage but do not authenticate a source.
- Listing archive entries and checking CRCs and digests are independent of graph decoding.
  An intact future inventory may be inspected even when decoding is unsupported. Refuse
  extraction when the ownership of an extension cannot be established.

## 4. Compatibility

| Graph | Proposed reader | Baseline main | v2.19.0 |
| --- | --- | --- | --- |
| Released v3 | In place | In place | In place |
| Development v4 records | In place | In place | Refuses the v4 record header |
| New native-only inventory | Dispatch on native headers | Ignores new attributes under format 1 or 2 | Limited to the native encodings it already supports |
| Format 3, unknown optional section | Preserve opaque bytes and answer from core data | Refuses the newer manifest | Predates manifest negotiation. Cannot be relied upon to enforce format 3 or preserve extensions |
| Format 3, unknown required section | Refuses decode | Refuses decode | Do not distribute to readers without negotiation |

Upgrade readers **and rewriters** before enabling extension writes. Retain a known-good
copy and original inputs for rollback. Do not strip a seal or relabel files. A future
required capability must either trigger an existing reject condition in pre-manifest
readers or be kept out of their deployment.

## 5. Publication and failure handling

1. Stage native files and added sections. Stream digests and write the verified inventory
   last. Check destination ownership before publication. A failed save leaves the original usable.
2. Resaving the same graph preserves every unmentioned section. Check the original
   payload and the staged digest. Plain addition rejects duplicate IDs. Replacement or
   removal names the affected IDs explicitly and checks the graph generation observed at
   load. A stale handle cannot edit a different generation.
3. A fresh analysis may reassign node IDs. Do not attach an old index to its output.
   Refuse an in-place rebuild that would discard unknown data. Build to a new path and
   let the extension owner regenerate the payload for the new graph.
4. Pack and unpack retain the exact section and manifest bytes. Check the destination
   before extraction and reject conflicting extensions, links or aliases. Extraction
   publishes individual files. For a directory-wide atomic switch, extract and verify
   into a new location first. A changed manifest invalidates generation-bound caches.

## 6. Merge criteria

- Have each reader load a fixture from the other writer. Check version, bytes and actual
  graph content. Share malformed declarations. Exercise v3/v4, parallel edges, explicit
  edits, unsupported requirements, same-size corruption, absence, links and archive ranges.
- Check directories, archives and resaves, including complete typed answers and graph
  provenance. A single graph can establish correctness only.
- Pin candidate, current main and the most recently published stable release. Run the
  same 64 real graphs and 73 query cases in six interleaved permutations. Fully consume
  results. Take p50 and p95 per case within each block and weight the blocks equally.
  Retain failures, raw measurements, absolute deltas and paired ranges. Show an actual
  refusal for unsupported comparisons. Never substitute zero.
- Assess build through usable save, load through readiness and query separately. Apply
  the 5% limits on total CPU and peak process RSS independently. Cap JAR heaps at
  4 GiB and APK heaps at 8 GiB. Separate the cost of ignoring optional data from using it.
- Keep all [verification requirements](../CONVENTIONS.md#verification-and-benchmarks)
  and CI gates. A design, a test pass or a gain on one operation cannot establish readiness.
