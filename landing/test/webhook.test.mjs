// Run with `npm test` from landing/. Uses Node's built-in test runner.
import { test, beforeEach } from 'node:test';
import assert from 'node:assert/strict';
import Stripe from 'stripe';
import { installFakeNetwork, fakeResponse, streamRequest } from './helpers.mjs';

const { default: handler } = await import('../pages/api/webhook.js');
const stripe = new Stripe(process.env.STRIPE_SECRET_KEY);

const LICENSE_KEY = /^SS-[0-9A-F]{8}(-[0-9A-F]{8}){3}$/;

let net;
beforeEach(() => {
  net = installFakeNetwork();
});

async function deliver(session) {
  const payload = JSON.stringify({
    id: 'evt_test',
    object: 'event',
    type: 'checkout.session.completed',
    data: { object: session },
  });
  const req = streamRequest(payload, {
    headers: {
      'stripe-signature': stripe.webhooks.generateTestHeaderString({
        payload,
        secret: process.env.STRIPE_WEBHOOK_SECRET,
      }),
    },
  });
  const res = fakeResponse();
  await handler(req, res);
  return res;
}

const streamSalvageSession = (id = 'cs_test_streamsalvage') => ({
  id,
  object: 'checkout.session',
  mode: 'payment',
  metadata: { product: 'StreamSalvage' },
  customer_details: { email: 'buyer@example.com', name: 'Buyer' },
});

const storedLicenseKeys = () =>
  [...net.store.keys()].filter((k) => k.startsWith('license:')).map((k) => k.slice(8));

const emailedKeys = () =>
  net.emails.map((email) => email.htmlContent.match(/SS-[0-9A-F-]{35}/)[0]);

test('a StreamSalvage purchase gets a license key stored and emailed', async () => {
  const res = await deliver(streamSalvageSession());

  assert.equal(res.statusCode, 200);
  assert.equal(storedLicenseKeys().length, 1);
  assert.match(storedLicenseKeys()[0], LICENSE_KEY);
  assert.equal(net.emails.length, 1);
  assert.equal(net.emails[0].to[0].email, 'buyer@example.com');
  assert.deepEqual(emailedKeys(), storedLicenseKeys());
});

test("another product's checkout on the shared Stripe account gets no license key", async () => {
  const res = await deliver({
    id: 'cs_test_other_product',
    object: 'checkout.session',
    mode: 'subscription',
    metadata: { plan: 'growth', clerk_user_id: 'user_test' },
    customer_details: { email: 'someone@example.com', name: 'Someone' },
  });

  assert.equal(res.statusCode, 200);
  assert.deepEqual(storedLicenseKeys(), []);
  assert.deepEqual(net.emails, []);
});

test('a checkout with no product metadata gets no license key', async () => {
  const res = await deliver({
    id: 'cs_test_no_metadata',
    object: 'checkout.session',
    mode: 'payment',
    metadata: {},
    customer_details: { email: 'someone@example.com', name: 'Someone' },
  });

  assert.equal(res.statusCode, 200);
  assert.deepEqual(storedLicenseKeys(), []);
  assert.deepEqual(net.emails, []);
});

test('a failed license email makes the webhook fail so Stripe retries it', async () => {
  net.brevoFailing = true;

  const res = await deliver(streamSalvageSession());

  assert.equal(res.statusCode, 500);
});

test('a retry after a failed email sends the buyer the key issued the first time', async () => {
  net.brevoFailing = true;
  await deliver(streamSalvageSession());
  const [issuedKey] = storedLicenseKeys();

  net.brevoFailing = false;
  const res = await deliver(streamSalvageSession());

  assert.equal(res.statusCode, 200);
  assert.deepEqual(storedLicenseKeys(), [issuedKey]);
  assert.deepEqual(emailedKeys(), [issuedKey]);
});

test('a redelivered event after a successful email sends nothing more', async () => {
  await deliver(streamSalvageSession());
  const [issuedKey] = storedLicenseKeys();

  const res = await deliver(streamSalvageSession());

  assert.equal(res.statusCode, 200);
  assert.deepEqual(storedLicenseKeys(), [issuedKey]);
  assert.equal(net.emails.length, 1);
});

test('a purchase is counted once, however many times Stripe delivers it', async () => {
  await deliver(streamSalvageSession());
  await deliver(streamSalvageSession());

  assert.equal(net.stats()['e:purchase'], 1);
});

test("another product's checkout is not counted as a purchase", async () => {
  await deliver({
    id: 'cs_test_other_product',
    object: 'checkout.session',
    mode: 'subscription',
    metadata: { plan: 'growth' },
    customer_details: { email: 'someone@example.com', name: 'Someone' },
  });

  assert.deepEqual(net.stats(), {});
});
