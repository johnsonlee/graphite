# Generic fact catalogue v3

The persisted catalogue version describes how a reader can open an immutable dataset. Qualification items attach evidence and typed coverage domains to occurrences. Published projections declare how consumers can interpret or select rows. Their logical rules are documented in [the qualification contract](universal-schema-qualification.md).

## Physical entries

| Entry | Contents |
| --- | --- |
| `graph.facts.catalog.json` | Existing catalogue envelope with `version: 3`, the full `spec`, ordered family payload seals and an optional `qualification_payload` seal. |
| Family entry | Existing v1/v2 record framing, counts and digest. |
| `graph.facts.qualification` | Exactly one qualification stream when `spec.qualification` exists, including a zero-byte file for an explicitly empty inventory. |
| `graph.facts.catalog.sha256` | Existing SHA-256 over the exact bytes of the catalogue. A snapshot dependency binds the scope, legacy base digest and catalogue digest. |

Each qualification frame starts with a four-byte unsigned big-endian length followed by that many bytes of UTF-8 JSON for one item. The length is between one byte and 4 MiB. The seal contains the byte count and lowercase SHA-256 of the complete framed stream, including every length prefix. The reader checks exact end of file, digest and counts before acknowledging completion. Reordering items changes the digest. The legacy base binding excludes all generic entries.

The optional `spec.qualification` has `version: 1` and `counts` with all seven unsigned 64-bit counts: `runs`, `bases`, `batches`, `batch_members`, `assignments`, `domains` and `claims`. Counts must sum without overflow. Each kind consumes its own count. A missing or null item, unadvertised entry, missing declared entry or unsupported grammar fails validation. Omission of the inventory represents historical or unavailable qualification. An explicitly empty inventory asserts only the absence of qualification items in this dataset.

`spec.projections` contains complete immutable declarations including their typed operation parameters. An unknown operation can be retained and discovered. Executing a binding requires support for that operation and its declared requirements. Composing conflicting declarations of the same projection revision fails. The separate optional `projection_applicability` list identifies which bindings apply to this snapshot. It is part of the snapshot catalogue and leaves the complete immutable projection declaration intact. Datasets without these extensions retain their original v1 or v2 output.

## Reading and exchange

Opening an inventory verifies its catalogue and declared file lengths. An ordinary family scan reads the selected data and its dependencies. A qualified view also reads the sealed item streams of its selected dependency closure, validates local and direct foreign references against their exact snapshots and resolves evidence using the shared work budget. Full validation includes every declared stream. The native qualified view currently bounds the combined closure at 65,536 items and 32 MiB of encoded qualification payload. Validation and evaluation also enforce the schema's work and depth bounds plus the caller's cancellation and resource limits.

`facts export` writes `spec.json`, `records.ndjson` and, exactly when advertised, `qualification.ndjson`. Restore the third file with `facts import --qualification FILE`. A declared empty stream requires an empty file. The producer-facing Web JSON document uses version 3 and the sole required capability `graphite.dataset/2`. Its `facts.qualificationItems` array follows the same presence rule. Protobuf IR v3 uses the same capability, individual qualification item frames and an independent final qualification count.

A new Web producer may use its temporary `producerNodeScope` as the spec's base binding. Import resolves typed node references in rows, qualification locators, domains and typed parameters against the staged base. An already published projection must carry its bound parameters. Text, opaque payloads, record IDs and dataset scopes retain their meaning. First publication against two different bases can produce incompatible declarations of the same projection revision. Composition reports that conflict. External references require explicitly supplied exact dependencies. The Rust JSON export streams the complete `facts` member with the original binding, to be paired with its matching frontend base.
