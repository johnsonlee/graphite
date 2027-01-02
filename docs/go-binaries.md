# Query a compiled Go program

Use the executable that was actually deployed. Graphite reads its bytes without running
it. The built-in Rust frontend needs neither the source tree nor a Go installation.

```sh
graphite build ./service -o service.graphite
graphite verify service.graphite
graphite query service.graphite \
  "UNWIND facts('go', 'binary', 1) AS g
   UNWIND g.records AS b
   RETURN g.graphId, b.path, b.go_version, b.format, b.arch, b.sha256"
```

Automatic selection checks the container and Go build-info marker within a bounded
probe. Use `graphite build --lang go ./service -o service.graphite` to select the parser
directly and see Go-specific errors. `--lang golang` is an alias. Provide one regular
file per build. The digest in `binary` identifies the input. The adjacent
`.graphite.sha256` file identifies the resulting archive.

Supported inputs are little-endian 64-bit ELF, thin Mach-O and PE executables for
amd64 and arm64 with Go 1.18+ inline build info and a compatible PC/line table.
Go's `-ldflags="-s -w"` normally leaves both intact. Packed images, universal
Mach-O containers, source directories, static archives and binaries with missing or
inconsistent required metadata are outside this contract. A failed build leaves an
existing output archive alone.

## Find calls and their source coordinates

Use the Graphite Cypher dialect. Each graph carries a checked, versioned inventory
of facts. Native symbols have no guaranteed source signature. This frontend stores
its data in the inventory and leaves the conventional node and edge tables empty.
A node count of zero can therefore be expected even for a large Go program.

```cypher
UNWIND facts('go', 'call-site', 1) AS g
UNWIND g.records AS c
WITH g, c WHERE c.caller.key.symbol = 'main.main'
RETURN g.graphId, c.pc, c.kind, c.target_pc, c.callee.key.symbol AS callee,
       c.file, c.line, c.runtime_operation
```

A direct call has a target PC. Graphite sets `callee` only when that target is an
indexed function entry. A register or memory call has `kind = 'indirect'` with no
claimed target. Inlining, dead-code elimination, wrappers and tail jumps can all
change what appears here. A source call may no longer exist as a machine call.
File paths and lines come from the linked PC table. Paths may reflect `-trimpath`
or include local build paths.

## Inspect the evidence

All families use the `go` namespace and version 1. Addresses are hexadecimal strings
in the linked image, including the PE image base. They are local to that image.
Keep `g.graphId` in cross-graph queries and join references within the same graph.
A function key contains both `entry` and `symbol`. A type key contains `address` and
`name`. For example, `c.caller.key.entry` follows the caller reference to its entry PC.

| Family | Fields and meaning |
| --- | --- |
| `binary` | `sha256`, `format`, `arch`, `go_version`, optional main package `path` |
| `module` | Build-info `path`, `version`, `main`, `replacement`, `replacement_version` when recorded |
| `function` | `entry`, `symbol`, exclusive `end`, `decoded_end`, optional `file`, `line` and symbol-derived `package` |
| `call-site` | `pc`, `caller`, `kind`, optional `target_pc`, `callee`, `file`, `line`, `runtime_operation` |
| `branch` | `pc`, `caller`, `target_pc` and conditional `fallthrough` for recognized direct branches |
| `call-register` | `site` keyed by call PC, zero-based ABIInternal `slot`, observed `integer` or `address`, optional `utf8_candidate` |
| `type` | Runtime descriptor `address`, display `name` and `kind` |
| `field` | `owner` type reference, field `name`, display `type` and optional raw struct `tag` |
| `method` | `owner` type reference, method `name` and optional `entry` |
| `implementation` | Linked `itab` address, `interface` and `concrete` type references |

For instance, list the serialization tags retained by the linker.

```cypher
UNWIND facts('go', 'field', 1) AS g
UNWIND g.records AS f
WITH g, f WHERE f.tag IS NOT NULL
RETURN g.graphId, f.owner.key.name AS owner, f.name, f.type, f.tag
LIMIT 20
```

The four type-related families depend on readable, consistent runtime descriptors
and a known Go 1.22–1.26 layout. Graphite omits these families together if it cannot
validate them, including cases with unresolved relocations. Missing metadata leaves
the answer unknown. A linked interface table is evidence of implementation only.
It does not resolve a particular dynamic call.

Decoding is linear within each PCLN range and stops at the first undecodable
instruction. Compare `decoded_end` with `end` before drawing conclusions about
coverage. Linker build-ID markers and zero-length aliases have no decoded body.
Direct branches describe instruction targets. They do not establish reachability.
Recognized calls to runtime helpers mark goroutine creation, defer registration or
return, channel operations and select. For example, a call to `runtime.newproc`
has `runtime_operation = 'goroutine-start'`. This leaves the launched closure
unknown. Symbols such as `main.main.func1` retain their linked names.

Register records report selected constant materializations immediately before a
call. Tracking resets at known branch targets, calls, transfers and unmodeled
instructions. A jump table can bypass an assignment from either direction.
If a function contains an unresolved jump, Graphite omits its register records
but still reports calls and direct branches. An indirect call alone does not
cause this omission. Register slots cannot establish source parameter positions, stack
arguments or values on every execution path. A pointer followed by a length of
1–4096 bytes may designate readable UTF-8, including a byte slice. Treat the
candidate as a clue. Graphs can contain paths, module names, tags and embedded
text from the original executable. Handle shared archives accordingly.

## Reproduce the binary fixture check

From the repository root, with Go 1.22+ and Python 3 installed for fixture creation,
run the following commands.

```sh
cargo build --locked -p graphite-cli
python3 frontend/native/test/binary.py target/debug/graphite
```

The check cross-compiles ordinary and stripped Linux amd64, Darwin arm64 and Windows
amd64 binaries, removes the source tree and clears the CLI's executable search path.
It verifies the saved archives and queries the actual records after reopening.
