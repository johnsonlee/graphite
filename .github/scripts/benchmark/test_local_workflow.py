"""Exercise the public Actions job contract with offline GitHub responses."""

import os
from pathlib import Path
import subprocess
import tempfile
from textwrap import dedent
import unittest

WORKFLOW = (Path(__file__).parents[2] / 'workflows/benchmark.yml').read_text()


def run_step(name, directory, **env):
    step = WORKFLOW.split(f'    - name: {name}\n', 1)[1].split('\n    - ', 1)[0]
    script = dedent(step.split('      run: |\n', 1)[1])
    return subprocess.run(['bash', '-eo', 'pipefail', '-c', script], cwd=directory,
                          env={**os.environ, **env}, text=True, capture_output=True)


class WorkflowTest(unittest.TestCase):
    def test_required_check_needs_all_three_successes_on_every_pr(self):
        trigger = WORKFLOW.split('permissions:', 1)[0]
        self.assertIn("pull_request:\n    branches: ['**']", trigger)
        self.assertNotIn('paths', trigger)
        job = WORKFLOW.split('\n  benchmark-regression-gate:\n')[1]
        self.assertIn('if: always()', job)
        self.assertIn('needs: [harness, compare, local-evidence]', job)
        results = {'HARNESS_RESULT': 'harness', 'COMPARISON_RESULT': 'compare', 'LOCAL_RESULT': 'local-evidence'}
        name = 'Require hosted correctness, OOM and local performance evidence'
        ok = dict.fromkeys(results, 'success')
        self.assertEqual(run_step(name, None, **ok).returncode, 0)
        for var, dependency in results.items():
            self.assertIn(var + ': $' + '{{ needs.' + dependency + '.result }}', job)
            for result in ('skipped', 'failure', 'cancelled', ''):
                with self.subTest(job=dependency, result=result):
                    self.assertNotEqual(run_step(name, None, **{**ok, var: result}).returncode, 0)

    def test_missing_evidence_and_head_bound_download(self):
        name = 'Fetch the local series for this exact head as data'
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            gh = root / 'gh'
            head, commit = 'a' * 40, 'b' * 40
            env = dict(PATH=directory + os.pathsep + os.environ['PATH'], RUNNER_TEMP=directory,
                       PR_HEAD=head, SOURCE_REPO='fork/project')
            gh.write_text('#!/bin/bash\nexit 1\n')
            gh.chmod(0o755)
            missing = run_step(name, directory, **env)
            self.assertNotEqual(missing.returncode, 0)
            self.assertIn('Missing local real64 evidence', missing.stdout)
            gh.write_text(f"""#!/bin/bash
set -eu
if [[ $2 == repos/fork/project/git/ref/heads/benchmark-evidence/{head} ]]; then
  echo {commit}
else
  test "$4" = "repos/fork/project/contents/real64.json.gz?ref={commit}"
  printf 'receipt'
fi
""")
            fetched = run_step(name, directory, **env)
            self.assertEqual(fetched.returncode, 0, fetched.stderr)
            self.assertEqual((root / 'local-benchmark/real64.json.gz').read_bytes(), b'receipt')
