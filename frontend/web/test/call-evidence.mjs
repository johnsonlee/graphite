// Verify the qualification actually served after native archive persistence.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { createInterface } from 'node:readline';

export async function verifyCallEvidence(cli, graph, evaluation, syntax) {
  const server = spawn(cli, ['serve', '--graph', `web:${graph}`, '--port', '0'], { stdio: ['ignore', 'ignore', 'pipe'] });
  const stopped = once(server, 'close');
  const lines = createInterface({input:server.stderr});
  const timeout = setTimeout(() => server.kill(), 30000);
  try {
    let url;
    for await (const line of lines) {
      const m = /Listening on .*:(\d+)$/.exec(line);
      if (m) { url = `http://127.0.0.1:${m[1]}/api/facts`; break; }
    }
    assert.ok(url, 'native server did not bind its facts endpoint');
    const query = async operation => {
      const response = await fetch(url, {method:'POST', headers:{'content-type':'application/json'},
        body:JSON.stringify({graphs:['web'],operation}), signal:AbortSignal.timeout(5000)});
      const body = await response.text();
      assert.equal(response.status, 200, body);
      return JSON.parse(body).result;
    };
    const basisOf = async record => {
      const evidence = await query({kind:'evidence',record});
      assert.equal(evidence.support, 'grounded');
      assert.equal(evidence.bases.length, 1);
      assert.deepEqual(evidence.layers.map(layer => layer.target), [{kind:'family',definition:record.definition}]);
      const [{scope,id}] = evidence.bases;
      assert.equal(scope,record.scope);
      return (await query({kind:'qualification',scope,item_kind:'basis',id})).source;
    };
    assert.equal((await basisOf(syntax.reference)).kind, 'direct');
    const derived = await basisOf(evaluation.reference);
    assert.equal(derived.kind, 'derived');
    assert.ok(derived.premises.length > 0);
    return derived;
  } finally {
    clearTimeout(timeout);
    lines.close();
    server.kill();
    await stopped;
  }
}
