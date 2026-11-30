# Raw evidence for Attempts 338 and 339 (`docs/pr-229-acceptance.md`, section 6)

Kept in this commit and removed from the tree by the next one, as the earlier evidence was
(Attempts 334 to 336 at commit `ea4ac4c`, Attempt337 at `50b2f5a`). Produced on 2026-11-30 on
the same 4-vCPU cloud container; arms and corpora as sealed there.

`attempt338-339/seals.sha256`: the base and its copy (`560f1641…`), `10c6474` (`9d2df4e5…`),
Attempt338 before `cargo fmt` (`6677a190…`, counted once) and as committed (`713acc6c…`), both
attempts before formatting (`12fdcb05…`, counted once) and as committed (`9e4d84a1…`), which
every figure in the document is of; the two corpora's manifests and the two query catalogs.

- `attempt338-339/complex-instructions/`: the six complex queries over 8 graphs, one request
  each, counted on the four builds (`a338`, `a338a` unformatted; `a338b`, `a339` as committed),
  the two repeats of the two-hop case on `a339`, the six dumps of `a339`, the two-hop dump of
  `a338b` (the pair that shows the hash-key state by function) and the dump of
  `bi-global-target-support` on `10c6474` that the attempts started from.
- `attempt338-339/regression-73/`: the 73 cases over 64 graphs on `a339`
  (`counts-a339.json`, against the base and against `10c6474`), and the two group-count cases
  over 8 graphs on the base, `10c6474`, Attempt338 and Attempt339.
- `attempt338-339/complex-c4-16graphs-harness-order/`: the declared protocol (`PROTOCOL.md`,
  `declared.sha256`), 16 runs of base, its copy, `10c6474` and Attempt339 at concurrency 4 in
  the harness's request order (`runs/`), `analysis.md` as `analyze.py` printed it, and
  `interruptions.log`.
- `attempt338-339/unchanged-cases-diagnostic/`: the declared diagnostic and its eight runs of
  `10c6474` and Attempt339 serving only the three cases the attempts do not change.
- `attempt338-339/mutate338.py`, `mutate339.py` and their logs: the fourteen and seven
  mutations. `mutate338.log` holds the first run, in which "every first row is kept" failed
  only another module's test, and the reruns after the comparison's inputs were corrected.
- `attempt338-339/differentials-on-the-final-binary.log`: the fixture tests and the
  Kotlin-against-Rust suites on `9e4d84a1…`.
- `attempt338-339/ci/`: `semantic-transitions.json` of hosted run 46513966615 on `264d5b1`,
  `check_obs.py` and what it printed.
