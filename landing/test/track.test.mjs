import { test, beforeEach } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { installFakeNetwork, fakeResponse } from './helpers.mjs';

const { default: handler } = await import('../pages/api/track.js');
const { injectTrackingScript, readStats } = await import('../lib/stats.js');

const DESKTOP = 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/142.0 Safari/537.36';
const PHONE = 'Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 Mobile/15E148 Safari/604.1';

let net;
beforeEach(() => {
  net = installFakeNetwork();
});

async function track(body, { method = 'POST', headers = {} } = {}) {
  const res = fakeResponse();
  res.end = function end() {
    return this;
  };
  await handler(
    {
      method,
      body,
      headers: { host: 'www.streamsalvage.com', 'user-agent': DESKTOP, ...headers },
    },
    res,
  );
  return res;
}

test('counts a visit by landing page, device and referring site', async () => {
  const res = await track(
    { event: 'visit', path: '/guides/fix-corrupted-obs-recording', referrer: 'www.google.com' },
    { headers: { 'user-agent': PHONE, 'x-vercel-ip-country': 'US' } },
  );

  assert.equal(res.statusCode, 204);
  assert.deepEqual(net.stats(), {
    'e:visit': 1,
    'p:visit:/guides/fix-corrupted-obs-recording': 1,
    'd:visit:mobile': 1,
    'r:www.google.com': 1,
  });
});

test('a campaign tag replaces the referring site', async () => {
  await track({ event: 'visit', path: '/', referrer: 'www.reddit.com', source: 'producthunt' });

  assert.deepEqual(net.stats(), {
    'e:visit': 1,
    'p:visit:/': 1,
    'd:visit:desktop': 1,
    's:producthunt': 1,
  });
});

test('a click costs two counters: the total and the page it happened on', async () => {
  await track({ event: 'download_click', path: '/' });
  await track({ event: 'download_click', path: '/' });
  await track({ event: 'buy_click', path: '/' });

  assert.deepEqual(net.stats(), {
    'e:download_click': 2,
    'p:download_click:/': 2,
    'e:buy_click': 1,
    'p:buy_click:/': 1,
  });
  assert.equal(net.redisCommands.length, 6);
});

test('accepts a body sent as a JSON string', async () => {
  const res = await track(JSON.stringify({ event: 'buy_click', path: '/' }));

  assert.equal(res.statusCode, 204);
  assert.equal(net.stats()['e:buy_click'], 1);
});

test('keeps the event but drops a referrer or source that is not a plain name', async () => {
  await track({ event: 'visit', path: '/', referrer: 'evil.com/<script>', source: 'a b c' });

  assert.deepEqual(Object.keys(net.stats()).sort(), ['d:visit:desktop', 'e:visit', 'p:visit:/']);
});

test('refuses events the page script is not allowed to send', async () => {
  for (const event of ['purchase', 'checkout_created', 'pageview', 'cta_click', 'made_up', undefined]) {
    const res = await track({ event, path: '/' });
    assert.equal(res.statusCode, 400, `event=${event}`);
  }
  assert.deepEqual(net.stats(), {});
});

test('refuses a path that is not one of the site pages', async () => {
  for (const path of ['/admin', '/guides/../x', 'https://evil.example', '/guides/' + 'a'.repeat(200), 42]) {
    const res = await track({ event: 'visit', path });
    assert.equal(res.statusCode, 400, `path=${path}`);
  }
  assert.deepEqual(net.stats(), {});
});

test('does not count crawlers', async () => {
  const res = await track(
    { event: 'visit', path: '/' },
    { headers: { 'user-agent': 'Mozilla/5.0 (compatible; Googlebot/2.1; +http://www.google.com/bot.html)' } },
  );

  assert.equal(res.statusCode, 204);
  assert.deepEqual(net.stats(), {});
});

test('refuses events posted from another site', async () => {
  const res = await track(
    { event: 'visit', path: '/' },
    { headers: { origin: 'https://evil.example' } },
  );

  assert.equal(res.statusCode, 403);
  assert.deepEqual(net.stats(), {});
});

test('only accepts POST', async () => {
  const res = await track({ event: 'visit', path: '/' }, { method: 'GET' });

  assert.equal(res.statusCode, 405);
});

test('the tracking script is added once, just before the page closes', () => {
  const html = '<html><body><p>Hi</p></body></html>';

  const out = injectTrackingScript(html);

  assert.equal(out, '<html><body><p>Hi</p><script defer src="/t.js"></script></body></html>');
  assert.equal(injectTrackingScript(out), out);
});

test('the report adds up counters across days', async () => {
  const today = new Date().toISOString().slice(0, 10);
  const yesterday = new Date(Date.now() - 86400000).toISOString().slice(0, 10);
  net.hashes.set(`stats:${today}`, new Map([['e:visit', 3], ['e:download_click', 2]]));
  net.hashes.set(`stats:${yesterday}`, new Map([['e:visit', 4], ['e:buy_click', 1]]));

  const report = await readStats(7);

  assert.deepEqual(report.totals, { 'e:visit': 7, 'e:buy_click': 1, 'e:download_click': 2 });
  assert.equal(report.days.length, 7);
  assert.deepEqual(report.days.at(-1), { day: today, counters: { 'e:visit': 3, 'e:download_click': 2 } });
});

test('a flood of events stops being recorded, then counting resumes the next day', async (t) => {
  // Two days ahead, so earlier tests in this file do not share the day's allowance.
  t.mock.timers.enable({ apis: ['Date'], now: Date.now() + 2 * 86400000 });

  for (let i = 0; i < 700; i += 1) {
    await track({ event: 'buy_click', path: '/' });
  }
  const recordedDuringFlood = net.stats()['e:buy_click'];
  assert.equal(recordedDuringFlood, 500);

  t.mock.timers.tick(86400000 + 1000);
  await track({ event: 'buy_click', path: '/' });

  assert.equal(net.stats()['e:buy_click'], 1);
});

test('the index pages Vercel serves statically carry the tracking script themselves', () => {
  for (const file of ['../public/index.html', '../public/guides/index.html']) {
    const html = fs.readFileSync(new URL(file, import.meta.url), 'utf8');
    assert.equal(html.split('<script defer src="/t.js"></script>').length - 1, 1, file);
    assert.equal(injectTrackingScript(html), html, `${file} must not get a second tag`);
  }
});
