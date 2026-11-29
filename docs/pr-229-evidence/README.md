# Raw evidence for the query performance section of `docs/pr-229-acceptance.md`

Kept in this commit and removed from the tree by the next one, as the earlier evidence was.
Everything here was produced on the author's 4-vCPU cloud container (Linux 6.18, 15 GiB); the
paths inside the scripts are that machine's.

`query-instructions/`: what the engine executes, counted.
- `run.py` serves the 64 legacy-layout graphs under `valgrind --tool=callgrind`, requests each
  of the 73 cases once unmeasured and five times measured, and writes `counts.json`: per case,
  the instructions of each of the five requests and the SHA-256 of all six responses.
- `counts-<arm>.json`: base `70f908c`; `parent-78762ca`; and the cumulative candidate after
  each of Attempts 329 to 333. `<arm>-vs-base.txt` is `compare.py` on the pair.
- `dumps/`: the callgrind dump of the third request of `zero/global-wide-class-pair` (case 01)
  and `dense/global-wide-class-pair` (case 21) for every arm; `fdiff.py` diffs two by function.
- `kept-connection/`: `ka.py` counts a request on one HTTP/1.1 connection over every eighth
  graph; the dump of its fifth request for four arms; `idiff.py` diffs inclusive costs.
- `load-one-graph-totals.txt`: instructions to load one graph and answer `RETURN 1`.
- `inputs.sha256`: every binary, the manifest and the query catalog.

`pressure-rounds/`: latency, with a control.
- `PROTOCOL.md` was written at 11:22 UTC on 2026-11-29; the first run began at 12:31. It
  fixes the runs and the statistics. `run.sh` runs it, `analyze.py` and `section6.py` print
  every number the document quotes, `judge2.py` applies the tolerance rules of `CLAUDE.md`.
- `first-attempt331/`: the protocol on the binary of Attempt331 (`8d452661…`).
  `second-attempt333/`: again on the final binary (`ea2351fc…`). Each holds the 16 reports
  (`r<round>-<aa|ab>-<order>.report.json.xz`: every sample, the embedded oracles, the resource
  records), `run.log`, `analysis.txt`, `section6.txt` and `tolerance-verdicts.txt`.
  `aa` is the base against a byte-identical copy of itself; `ab` the base against the candidate.
