import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const workflow = readFileSync(new URL('../../workflows/build.yml', import.meta.url), 'utf8');
const repository = 'johnsonlee/graphite';

// These step conditions use the same boolean operators in Actions and JavaScript.
function scheduled(name: string, head: string | null, passed: boolean, actor = 'contributor') {
  const step = workflow.split(`    - name: ${name}\n`)[1]?.split('\n    - name:')[0];
  const condition = step?.match(/^      if: (.+)$/m)?.[1];
  assert.ok(condition, `missing condition for ${name}`);
  const github = {
    repository, actor, event_name: 'pull_request',
    event: { pull_request: { head: { repo: { full_name: head } }, user: { login: actor } } },
  };
  const steps = { coverage: { outcome: passed ? 'success' : 'skipped' } };
  return new Function('github', 'steps', 'always', 'success', 'failure', 'cancelled', `return ${condition}`)(
    github, steps, () => true, () => passed, () => !passed, () => false,
  );
}

const coverage = 'Comment coverage on PR';
const status = 'Update build status comment on PR';

for (const passed of [true, false]) {
  test(`read-only PR preserves ${passed ? 'passing' : 'failing'} checks without comment writes`, () => {
    for (const head of ['contributor/graphite', null, repository]) {
      const actor = head === repository ? 'dependabot[bot]' : 'contributor';
      const runs = (step: string) => scheduled(step, head, passed, actor);
      assert.equal(runs('Generate coverage report'), passed);
      assert.equal(runs('Enforce coverage threshold'), passed);
      assert.equal(runs('Preserve coverage diagnostics'), true);
      assert.equal(runs('Preserve failed test diagnostics'), !passed);
      assert.equal(runs(coverage), false);
      assert.equal(runs(status), false);
    }
  });

  test(`same-repository PR retains ${passed ? 'recovery' : 'failure'} reporting`, () => {
    assert.equal(scheduled(coverage, repository, passed), passed);
    assert.equal(scheduled(status, repository, passed), true);
  });
}
