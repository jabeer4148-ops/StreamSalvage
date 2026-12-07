import { test, beforeEach } from 'node:test';
import assert from 'node:assert/strict';
import { installFakeNetwork, fakeResponse } from './helpers.mjs';

const { default: handler } = await import('../pages/api/email-link.js');

let net;
beforeEach(() => {
  net = installFakeNetwork();
});

async function request(body, { method = 'POST', headers = {} } = {}) {
  const res = fakeResponse();
  await handler({ method, body, headers: { host: 'www.streamsalvage.com', ...headers } }, res);
  return res;
}

const everythingStored = () =>
  JSON.stringify([[...net.store], [...net.hashes].map(([k, h]) => [k, [...h]])]);

test('emails the download link to the address given', async () => {
  const res = await request({ email: 'Visitor@Example.com' });

  assert.equal(res.statusCode, 200);
  assert.equal(net.emails.length, 1);
  assert.equal(net.emails[0].to[0].email, 'visitor@example.com');
  assert.match(net.emails[0].htmlContent, /https:\/\/www\.streamsalvage\.com\/\?utm_source=email-link#download/);
});

test('counts the request so demand can be measured', async () => {
  await request({ email: 'visitor@example.com' });

  assert.equal(net.stats()['e:email_link'], 1);
});

test('sends one email, however often the same address is submitted that day', async () => {
  await request({ email: 'visitor@example.com' });
  const res = await request({ email: ' VISITOR@example.com ' });

  assert.equal(res.statusCode, 200);
  assert.equal(net.emails.length, 1);
  assert.equal(net.stats()['e:email_link'], 1);
});

test('never stores the address itself', async () => {
  await request({ email: 'visitor@example.com' });

  assert.doesNotMatch(everythingStored(), /visitor|example\.com/i);
});

test('rejects something that is not an email address', async () => {
  for (const email of ['', 'not-an-email', 'a@b', 'two@@example.com', 'x'.repeat(250) + '@example.com', undefined, 42]) {
    const res = await request({ email });
    assert.equal(res.statusCode, 400, `email=${String(email).slice(0, 30)}`);
  }
  assert.equal(net.emails.length, 0);
});

test('quietly ignores a form filled in by a bot', async () => {
  const res = await request({ email: 'visitor@example.com', website: 'http://spam.example' });

  assert.equal(res.statusCode, 200);
  assert.equal(net.emails.length, 0);
});

test('refuses requests posted from another site', async () => {
  const res = await request(
    { email: 'visitor@example.com' },
    { headers: { origin: 'https://evil.example' } },
  );

  assert.equal(res.statusCode, 403);
  assert.equal(net.emails.length, 0);
});

test('when the email cannot be sent, says so and lets the visitor try again', async () => {
  net.brevoFailing = true;
  const failed = await request({ email: 'visitor@example.com' });
  assert.equal(failed.statusCode, 502);
  assert.equal(net.stats()['e:email_link'], undefined);

  net.brevoFailing = false;
  const retried = await request({ email: 'visitor@example.com' });

  assert.equal(retried.statusCode, 200);
  assert.equal(net.emails.length, 1);
});

test('only accepts POST', async () => {
  const res = await request({ email: 'visitor@example.com' }, { method: 'GET' });

  assert.equal(res.statusCode, 405);
});

test('stops sending after the daily allowance, so the form cannot be used to spam', async (t) => {
  // Two days ahead, so earlier tests in this file do not share the day's allowance.
  t.mock.timers.enable({ apis: ['Date'], now: Date.now() + 2 * 86400000 });

  const statuses = [];
  for (let i = 0; i < 40; i += 1) {
    statuses.push((await request({ email: `visitor${i}@example.com` })).statusCode);
  }

  assert.equal(net.emails.length, 30);
  assert.deepEqual([...new Set(statuses.slice(30))], [429]);
});

test('the home page carries the form, hidden until the script decides, and its script parses', async () => {
  const { readFile } = await import('node:fs/promises');
  const html = await readFile(new URL('../public/index.html', import.meta.url), 'utf8');

  assert.match(html, /<form class="email-link" id="email-link" hidden/);
  assert.match(html, /name="website"[^>]*tabindex="-1"/);
  assert.match(html, /fetch\('\/api\/email-link'/);

  const scripts = [...html.matchAll(/<script>([\s\S]*?)<\/script>/g)].map((match) => match[1]);
  assert.ok(scripts.length > 0);
  for (const script of scripts) {
    assert.doesNotThrow(() => new Function(script));
  }
});
