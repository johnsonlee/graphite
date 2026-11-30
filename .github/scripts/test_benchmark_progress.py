"""Exercise the exact CI step with a fake foreground controller."""
import os
from pathlib import Path
import re
import signal
import subprocess
import tempfile
import textwrap
import unittest

WORKFLOW = Path(__file__).resolve().parents[1] / "workflows/benchmark.yml"
CONTROLLER = """#!/bin/bash
set -eu
test "$*" = "run --base-source base --head-source head --harness-source trusted --output benchmark-run"
mkdir -p benchmark-run/results/frontend/{base,head}
log=benchmark-run/results/frontend
printf '%s\\n' 'secret noise' '# Benchmark: example.Build' > "$log/base/jmh.stdout.log"
printf '# Param' > "$log/head/jmh.stdout.log"
# The base marker must reach the Actions console before the controller exits.
for ((i=0; i<100; ++i)); do
    if grep -Fq '[frontend/base] # Benchmark: example.Build' output; then break; fi
    sleep .1
done
grep -Fq '[frontend/base] # Benchmark: example.Build' output
printf 'eters: (corpus = tika)\\nsecret noise\\n' >> "$log/head/jmh.stdout.log"
if test "$MODE" = signal; then kill -TERM "$$"; fi
exit "$MODE"
"""


class BenchmarkProgressTest(unittest.TestCase):
    def test_delayed_files_and_controller_outcomes(self):
        block = WORKFLOW.read_text().split("      id: benchmark\n      run: |\n")[1].split("\n    - name:")[0]
        script = textwrap.dedent(block)
        for mode, expected in (("0", 0), ("17", 17), ("signal", 128 + signal.SIGTERM)):
            with self.subTest(mode=mode), tempfile.TemporaryDirectory() as td:
                root = Path(td)
                fake = root / "controller/graphite-benchmark"
                fake.parent.mkdir()
                fake.write_text(CONTROLLER)
                with (root / "output").open("w") as output:
                    run = subprocess.run(["bash", "-ex", "-o", "pipefail", "-c", script],
                                         cwd=root, env={**os.environ, "MODE": mode}, stdout=output,
                                         stderr=subprocess.STDOUT, timeout=20)
                observed = (root / "output").read_text()
                self.assertEqual(run.returncode, expected, observed)
                self.assertEqual([s for s in observed.splitlines() if s.startswith("[frontend/")], [
                    "[frontend/base] # Benchmark: example.Build",
                    "[frontend/head] # Parameters: (corpus = tika)",
                ])
                self.assertNotIn("secret noise", observed)
                with self.assertRaises(ProcessLookupError):
                    os.kill(int(re.search(r"^\+ observer=(\d+)$", observed, re.MULTILINE)[1]), 0)


if __name__ == "__main__":
    unittest.main()
