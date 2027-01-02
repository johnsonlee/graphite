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
    def test_bootstrap_checks_the_pinned_classifier_then_uses_base_even_if_head_replaces_it(self):
        name = 'Determine product impact from the complete diff'
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            def git(*args):
                return subprocess.check_output(['git', *args], cwd=root, text=True).strip()

            def revision():
                git('add', '.')
                git('-c', 'user.name=test', '-c', 'user.email=test@example.invalid',
                    '-c', 'commit.gpgSign=false', 'commit', '-qm', 'fixture')
                return git('rev-parse', 'HEAD')

            git('init', '-q')
            (root / 'README.md').write_text('base')
            base = revision()
            script = root / '.github/scripts/benchmark/local_pins.py'
            script.parent.mkdir(parents=True)
            script.write_bytes(Path(__file__).with_name('local_pins.py').read_bytes())
            first = revision()
            output = root / '.git/output'
            env = dict(PR_HEAD=first, TARGET_BASE=base, RUNNER_TEMP=str(root / '.git'),
                       GITHUB_OUTPUT=str(output), PR_NUMBER='301', GITHUB_REPOSITORY='johnsonlee/graphite')
            result = run_step(name, directory, **env)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(output.read_text(), 'scope=unaffected\n')
            script.write_text("print('unaffected')")
            (root / 'product').write_text('changed')
            env['PR_HEAD'] = revision()
            self.assertNotEqual(run_step(name, directory, **env).returncode, 0)
            env.update(TARGET_BASE=first, PR_NUMBER='302')
            result = run_step(name, directory, **env)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(output.read_text().splitlines()[-1], 'scope=required')

    def test_only_current_unaffected_scope_can_finish_without_local_receipts(self):
        name = 'Reject references that moved during hosted checks'
        with tempfile.TemporaryDirectory() as directory:
            gh = Path(directory, 'gh')
            gh.write_text('''#!/bin/bash
set -eu
test "$1" = api
test "$2" = repos/johnsonlee/graphite/commits/main
echo "$TIP"
''')
            gh.chmod(0o755)
            env = dict(PATH=directory + os.pathsep + os.environ['PATH'], GITHUB_REPOSITORY='johnsonlee/graphite',
                       TARGET_BASE='a' * 40, TIP='a' * 40, POLICY='', REFS='')
            for scope in ('required', '', 'unknown', 'unaffected'):
                for tip in ('a' * 40, 'b' * 40):
                    env.update(SCOPE=scope, TIP=tip)
                    with self.subTest(scope=scope, tip=tip):
                        step = run_step(name, directory, **env)
                        self.assertEqual(step.returncode == 0, scope == 'unaffected' and tip == env['TARGET_BASE'])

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
