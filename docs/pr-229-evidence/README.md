# Raw evidence for Attempt337 (`docs/pr-229-acceptance.md`, section 6)

Kept in this commit and removed from the tree by the next one, as the earlier evidence was
(the records behind Attempts 334 to 336 are at commit `ea4ac4c`). Produced on 2026-11-30 on
the same 4-vCPU cloud container; arms and corpora as sealed there.

`attempt337/seals.sha256`: the parent's binary (`835b0055…`, `649ab7f`), the first build of the
change (`a97a49c3…`, counted once, before `cargo fmt` moved a line) and the binary `10c6474`
builds to (`9d2df4e5…`), which every figure in the document is of.

- `attempt337/complex-instructions/`: the six complex queries over 8 graphs, counted
  (`a337b/counts.json`, `tables.md` against the base and Attempt336, the six dumps), and
  `mutate337.py`, the five mutations of the two lookups.
- `attempt337/query-instructions/`: the 73 cases counted (`counts-attempt337.json`,
  `a337-vs-base.txt`, `a337-vs-a336.txt`) and the dump of `shape-count-traversal` in both
  builds, where the sweep's closure executes 1.8% more than in Attempt336.
- `attempt337/complex-c4-16graphs/`: the declared protocol (`PROTOCOL.md`, `declared.sha256`),
  16 runs of base, its copy, `649ab7f` and `10c6474` at concurrency 4 with a request order per
  block (`runs/`), `analysis.md` as `analyze.py` printed it, and `interruptions.log`.
- `attempt337/differentials-on-the-final-binary.log`: the fixture tests and the Kotlin-against-Rust
  suites on `9d2df4e5…`.
- `attempt337/ci/check_obs.py`: compares a CI run's `semantic-transitions.json` with
  `PR229_OBSERVATIONS`, row for row.
