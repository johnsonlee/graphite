import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, readFileSync, writeFileSync, mkdirSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';

test('workflow source resolution permits base advancement without trusting the candidate controller', () => {
  const directory = mkdtempSync(path.join(tmpdir(), 'graphite-sources-'));
  const git = (...args: string[]) => {
    const result = spawnSync('git', args, { cwd: directory, encoding: 'utf8' });
    assert.equal(result.status, 0, result.stderr);
    return result.stdout.trim();
  };
  try {
    git('init', '-q');
    git('config', 'user.name', 'Source resolution test');
    git('config', 'user.email', 'test@example.invalid');
    const commit = (message: string) => {
      git('add', '.');
      git('commit', '-qm', message, '--allow-empty');
      return git('rev-parse', 'HEAD');
    };
    const root = commit('common history');
    const anchor = commit('pre-migration base');
    writeFileSync(path.join(directory, 'main.txt'), 'independent main change');
    const advanced = commit('advanced main');
    mkdirSync(path.join(directory, 'benchmark'));
    writeFileSync(path.join(directory, 'benchmark/Cargo.toml'), '# trusted controller');
    const snapshot = commit('reviewed migration snapshot');
    writeFileSync(path.join(directory, 'benchmark/Cargo.toml'), '# newer trusted controller');
    const trusted = commit('land newer controller');
    git('checkout', '--detach', anchor);
    mkdirSync(path.join(directory, 'benchmark'));
    writeFileSync(path.join(directory, 'benchmark/Cargo.toml'), '# candidate must not choose policy');
    const head = commit('candidate');
    git('checkout', '--detach', root);
    const unrelated = commit('sibling history outside migration ancestry');
    git('checkout', '--detach', head);

    const workflow = readFileSync(new URL('../../workflows/benchmark.yml', import.meta.url), 'utf8');
    const block = workflow.split('    - name: Resolve product ancestry and trusted controller source\n')[1]
      .split('    - name: Checkout trusted controller and frontend harness\n')[0];
    const script = block.split('      run: |\n')[1].split('\n').map(line => line.slice(8)).join('\n');
    const anchorMatch = script.match(/git merge-base --is-ancestor ([0-9a-f]{40})/);
    const pinMatch = script.match(/controller_ref=([0-9a-f]{40})/);
    assert.ok(anchorMatch);
    assert.ok(pinMatch);
    // Substitute real fixture commits for the immutable repository-specific anchors.
    const runnable = script.replace(anchorMatch[1], anchor).replace(pinMatch[1], snapshot);
    const run = (base: string, overrides: Record<string, string> = {}) => {
      const output = path.join(directory, 'output');
      writeFileSync(output, '');
      const result = spawnSync('bash', ['-e', '-o', 'pipefail', '-c', runnable], {
        cwd: directory, encoding: 'utf8', env: { ...process.env,
          TARGET_BASE: base, PR_HEAD: head, PR_NUMBER: '179', GITHUB_REPOSITORY: 'johnsonlee/graphite',
          GITHUB_OUTPUT: output, ...overrides },
      });
      return { status: result.status, output: readFileSync(output, 'utf8'), error: result.stderr };
    };
    for (const base of [anchor, advanced]) {
      const result = run(base);
      assert.equal(result.status, 0, result.error);
      assert.equal(result.output, `comparison-base=${anchor}\ncontroller-ref=${snapshot}\n`);
      assert.ok(!result.output.includes(`controller-ref=${head}`));
    }
    // Once available, the target's controller takes precedence, for all PRs.
    const normal = run(trusted, { PR_NUMBER: '180' });
    assert.equal(normal.status, 0, normal.error);
    assert.equal(normal.output, `comparison-base=${anchor}\ncontroller-ref=${trusted}\n`);
    for (const [base, overrides] of [
      [advanced, { PR_NUMBER: '180' }],
      [advanced, { GITHUB_REPOSITORY: 'someone/graphite' }],
      [advanced, { PR_HEAD: anchor }],
      [unrelated, {}],
    ] as [string, Record<string, string>][]) {
      const result = run(base, overrides);
      assert.notEqual(result.status, 0);
      assert.equal(result.output, '');
    }
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

test('hosted summaries and the comment artifact contain only the gate verdict and identity', t => {
  const workflow = readFileSync(new URL('../../workflows/benchmark.yml', import.meta.url), 'utf8');
  const block = workflow.split('    - name: Publish only the correctness and OOM verdict\n')[1]
    .split('    - name: Retain the gate result for the PR comment\n')[0];
  const script = block.split('      run: |\n')[1].split('\n').map(line => line.slice(8)).join('\n');
  assert.match(workflow, /path: gate-result\//);
  for (const name of ['suite.json', 'report.json']) {
    assert.ok(workflow.includes('!benchmark-run/results/**/' + name));
  }
  assert.doesNotMatch(workflow, /path: benchmark-run\/report|cat benchmark-run\/report/);
  for (const passed of [true, false, undefined, 'false']) {
    const directory = mkdtempSync(path.join(tmpdir(), 'graphite-verdict-'));
    t.after(() => rmSync(directory, { recursive: true, force: true }));
    const source = path.join(directory, 'benchmark-run/report');
    mkdirSync(source, { recursive: true });
    const verdict = { baseSha: 'a'.repeat(40), headSha: 'b'.repeat(40), passed };
    if (passed !== undefined) {
      writeFileSync(path.join(source, 'report.json'), JSON.stringify({
        ...verdict, suites: [{ suite: 'fixture', checks: [{ passed }], timings: [{ deltaMs: 123 }] }], errors: ['CPU and RSS'],
      }));
    }
    writeFileSync(path.join(source, 'summary.md'), 'Legacy p95 table');
    const summary = path.join(directory, 'summary');
    const result = spawnSync('bash', ['-c', script], {
      cwd: directory, encoding: 'utf8', env: { ...process.env, GITHUB_STEP_SUMMARY: summary },
    });
    assert.equal(result.status === 0, passed === true, result.stderr);
    if (typeof passed !== 'boolean') continue;
    assert.deepEqual(JSON.parse(readFileSync(path.join(directory, 'benchmark-run/checks.json'), 'utf8')),
      [{ suite: 'fixture', checks: [{ passed }] }]);
    const artifact = path.join(directory, 'gate-result');
    assert.deepEqual(JSON.parse(readFileSync(path.join(artifact, 'report.json'), 'utf8')), verdict);
    const text = readFileSync(summary, 'utf8');
    assert.equal(text, readFileSync(path.join(artifact, 'summary.md'), 'utf8'));
    assert.equal(text.trim(), passed ? 'Correctness and OOM checks passed.' : 'Correctness or OOM checks failed.');
  }
});
