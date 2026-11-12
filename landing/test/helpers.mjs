// Shared test harness. The handlers run for real (genuine Stripe signature
// verification, the real Upstash client); only the network edge is replaced:
// global fetch is pointed at an in-memory Redis and a recording Brevo stub.
import { Readable } from 'node:stream';

process.env.STRIPE_SECRET_KEY = 'sk_test_dummy';
process.env.STRIPE_WEBHOOK_SECRET = 'whsec_test_dummy';
process.env.KV_REST_API_URL = 'https://redis.invalid';
process.env.KV_REST_API_TOKEN = 'dummy';
process.env.BREVO_API_KEY = 'dummy';

export function installFakeNetwork() {
  const net = {
    store: new Map(),
    redisCommands: [],
    emails: [],
    brevoFailing: false,
  };

  function runRedis([command, key, value, ...options]) {
    switch (String(command).toLowerCase()) {
      case 'get':
        return net.store.has(key) ? net.store.get(key) : null;
      case 'set': {
        const nx = options.some((o) => String(o).toLowerCase() === 'nx');
        if (nx && net.store.has(key)) return null;
        net.store.set(key, String(value));
        return 'OK';
      }
      default:
        throw new Error(`Fake Redis does not implement ${command}`);
    }
  }

  // The Upstash client asks for base64-encoded string results.
  const encode = (result) =>
    typeof result === 'string' ? Buffer.from(result).toString('base64') : result;

  globalThis.fetch = async (url, init) => {
    const body = JSON.parse(init.body);
    if (String(url).startsWith('https://redis.invalid')) {
      // Commands arrive singly ([cmd, ...]) or as a pipeline ([[cmd, ...], ...]).
      const isPipeline = Array.isArray(body[0]);
      const commands = isPipeline ? body : [body];
      net.redisCommands.push(...commands);
      const results = commands.map((c) => ({ result: encode(runRedis(c)) }));
      return new Response(JSON.stringify(isPipeline ? results : results[0]), { status: 200 });
    }
    if (String(url).startsWith('https://api.brevo.com')) {
      if (net.brevoFailing) {
        return new Response('{"message":"simulated outage"}', { status: 503 });
      }
      net.emails.push(body);
      return new Response('{}', { status: 201 });
    }
    throw new Error(`Unexpected outbound request to ${url}`);
  };

  return net;
}

export function fakeResponse() {
  return {
    statusCode: null,
    body: null,
    status(code) {
      this.statusCode = code;
      return this;
    },
    json(body) {
      this.body = body;
      return this;
    },
  };
}

export function streamRequest(payload, { method = 'POST', headers = {} } = {}) {
  const req = Readable.from([Buffer.from(payload)]);
  req.method = method;
  req.headers = headers;
  return req;
}
