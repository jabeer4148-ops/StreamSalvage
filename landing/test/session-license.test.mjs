import { test, beforeEach } from 'node:test';
import assert from 'node:assert/strict';
import { installFakeNetwork, fakeResponse } from './helpers.mjs';

const { default: handler } = await import('../pages/api/session-license.js');

const SESSION_ID = 'cs_test_a1B2c3D4e5F6g7H8i9J0';
const KEY = 'SS-0123ABCD-4567EF01-89ABCDEF-01234567';

let net;
beforeEach(() => {
  net = installFakeNetwork();
});

async function call({ method = 'GET', query = {} } = {}) {
  const res = fakeResponse();
  await handler({ method, query }, res);
  return res;
}

test('returns the license key issued for a checkout session', async () => {
  net.store.set(`session:${SESSION_ID}`, KEY);

  const res = await call({ query: { session_id: SESSION_ID } });

  assert.equal(res.statusCode, 200);
  assert.deepEqual(res.body, { licenseKey: KEY });
});

test('reports a session with no key yet as pending', async () => {
  const res = await call({ query: { session_id: SESSION_ID } });

  assert.equal(res.statusCode, 404);
  assert.equal(res.body.pending, true);
});

test('rejects a malformed session id without touching the license store', async () => {
  for (const session_id of [undefined, '', 'license:SS-1', 'cs_test_../x', ['cs_test_a', 'cs_test_b']]) {
    const res = await call({ query: { session_id } });
    assert.equal(res.statusCode, 400, `session_id=${JSON.stringify(session_id)}`);
  }
  assert.deepEqual(net.redisCommands, []);
});

test('only answers GET requests', async () => {
  const res = await call({ method: 'POST', query: { session_id: SESSION_ID } });

  assert.equal(res.statusCode, 405);
});
