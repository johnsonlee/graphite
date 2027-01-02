# CI scripts

English · [简体中文](README.zh.md)

CI helpers are primarily TypeScript, executed directly with Bun. The coverage gate
uses Python's standard-library XML parser (`check-coverage.py`) to validate all seven
JVM modules' Kover reports and enforce the exact 100% line threshold; console logs
and a native Kover verification task without configured rules are not coverage evidence.
Missing, malformed, duplicate, unknown or zero-total module reports fail the gate.
The Bun runtime version is pinned in the `packageManager` field of `package.json`;
`bun.lock` pins the development
dependencies. Scripts use built-in modules and the existing `gh`, Java and
binary-inspection tools, with no runtime npm dependencies.

| Directory | Responsibility |
| --- | --- |
| `benchmark/` | Export, submit and verify [local real64 evidence](../../benchmark/README.md#submit-local-evidence). Validate workflow and product identities before publishing the hosted report comment. |
| `checks/` | Check actual CLI/JVM launch behavior and static Linux release binaries. |
| `release/` | Parse release tags and publish immutable releases with resumable draft uploads. |

The Rust controller in the repository's root `benchmark/` executes benchmarks,
checks correctness/OOM evidence, and generates reports. The TypeScript benchmark
helper handles GitHub comment transport.

Run the same validation as CI from this directory:

```sh
bun install --frozen-lockfile
bun run check
bun test
python3 -m unittest discover -s . -p test_check_coverage.py -v
python3 -m unittest discover -s benchmark -p 'test_local_*.py' -v
```

Type checking is separate from runtime execution. Tests use temporary fixtures and
stub GitHub transports; the release integration test also runs the real `gh` CLI against
a local HTTP API over a Unix socket, with isolated configuration and a fake token. It covers
uploads, draft recovery, pagination, digest fallback and immutable reruns without publishing
releases or comments. This verifies the client transport, not GitHub permissions or release
policy. It requires `gh` and a Unix host; a real prerelease remains a separate publishing action. `checks/` also runs
against the real Rust CLI, JVM frontend and Linux binary in the Rust workflow. JVM
configuration assertions live in `benchmark/jvm/` and use MXBeans inside the actual
frontend process; TypeScript prepares the check and compares saved graph outputs.
These integration tests require JDK 17.

The required unit-test job checks the PR's scripts. The benchmark workflow checks its
trusted controller snapshot's publisher. The comment workflow executes the publisher
from the trusted default-branch workflow revision and reads downloaded reports as data.
All of `.github/` remains covered by owner review.
