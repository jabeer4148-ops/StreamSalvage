import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import Stripe from 'stripe';
import { installFakeNetwork, fakeResponse } from './helpers.mjs';

process.env.STRIPE_PRICE_ID = 'price_dummy';
const { default: handler } = await import('../pages/api/create-checkout.js');

// Stripe's Node client does not use fetch, so replace the one call it makes.
const sessions = [];
Object.getPrototypeOf(new Stripe('sk_test_dummy').checkout.sessions).create = async (params) => {
  sessions.push(params);
  return { url: 'https://checkout.stripe.com/test' };
};

test('starts a checkout that the webhook will issue a license for', async () => {
  const net = installFakeNetwork();
  const res = fakeResponse();

  await handler({ method: 'POST', headers: { origin: 'https://www.streamsalvage.com' } }, res);

  assert.equal(res.statusCode, 200);
  assert.equal(res.body.url, 'https://checkout.stripe.com/test');
  assert.equal(sessions.length, 1);
  // The webhook ignores sessions without this tag, so the buyer would get no key.
  assert.equal(sessions[0].metadata.product, 'StreamSalvage');
  assert.match(sessions[0].success_url, /\/success\/\?session_id=\{CHECKOUT_SESSION_ID\}$/);
  assert.equal(net.stats()['e:checkout_created'], 1);
});

test('the home page has a working Buy button and no unavailable note', () => {
  const html = fs.readFileSync(new URL('../public/index.html', import.meta.url), 'utf8');

  // public/t.js counts Buy clicks by looking for this onclick.
  assert.match(html, /<button[^>]*onclick="handleBuyClick\(event\)"[^>]*>Buy StreamSalvage - \$29<\/button>/);
  assert.match(html, /async function handleBuyClick\(event\)/);
  assert.match(html, /fetch\('\/api\/create-checkout'/);
  assert.doesNotMatch(html, /temporarily unavailable/);
});
