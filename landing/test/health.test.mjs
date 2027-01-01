import { test, beforeEach } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { installFakeNetwork, fakeResponse } from './helpers.mjs';

const { default: handler } = await import('../pages/api/health.js');

let net;
beforeEach(() => {
  net = installFakeNetwork();
});

async function call(method = 'GET') {
  const res = fakeResponse();
  await handler({ method, headers: {} }, res);
  return res;
}

test('touches the license database, so it is never idle long enough to be archived', async () => {
  const res = await call();

  assert.equal(res.statusCode, 200);
  assert.deepEqual(res.body, { ok: true });
  assert.equal(net.redisCommands.length, 1);
  assert.deepEqual(net.emails, []);
});

test('when the database is unreachable, reports it and emails support once', async () => {
  const working = globalThis.fetch;
  globalThis.fetch = async (url, init) => {
    if (String(url).startsWith('https://redis.invalid')) throw new TypeError('fetch failed');
    return working(url, init);
  };

  const first = await call();
  const second = await call();

  assert.equal(first.statusCode, 503);
  assert.equal(second.statusCode, 503);
  assert.equal(net.emails.length, 1);
  assert.equal(net.emails[0].to[0].email, 'support@streamsalvage.com');
});

test('only answers GET requests', async () => {
  assert.equal((await call('POST')).statusCode, 405);
});

test('Vercel runs the check every day', () => {
  const { crons } = JSON.parse(fs.readFileSync(new URL('../vercel.json', import.meta.url), 'utf8'));

  assert.deepEqual(crons, [{ path: '/api/health', schedule: '0 6 * * *' }]);
});
