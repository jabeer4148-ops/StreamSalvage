import { Redis } from '@upstash/redis';
import { createDailyLimit } from '../../lib/rateLimit.js';

// Upstash archives a free database after 14 days without a command. That
// happened in mid-2026: every license check failed and nobody noticed. Vercel
// calls this once a day (see "crons" in vercel.json), which keeps the database
// in use and emails support if it cannot be reached.
const redis = new Redis({
  url: process.env.KV_REST_API_URL,
  token: process.env.KV_REST_API_TOKEN,
  retry: { retries: 1 },
});

const mayAlert = createDailyLimit(1);

async function alertSupport() {
  const response = await fetch('https://api.brevo.com/v3/smtp/email', {
    method: 'POST',
    headers: {
      'Content-Type': 'application/json',
      'api-key': process.env.BREVO_API_KEY,
    },
    body: JSON.stringify({
      sender: { name: 'StreamSalvage', email: 'support@streamsalvage.com' },
      to: [{ email: 'support@streamsalvage.com' }],
      subject: 'StreamSalvage: license database is down',
      htmlContent:
        '<p>The daily check could not reach the license database. Buyers cannot get or validate a license key until it is back.</p><p>Check the Upstash database under Storage in the Vercel project.</p>',
    }),
  });
  if (!response.ok) throw new Error(`Brevo error: ${await response.text()}`);
}

export default async function handler(req, res) {
  if (req.method !== 'GET') {
    return res.status(405).json({ error: 'Method not allowed' });
  }

  try {
    await redis.set('health:last', new Date().toISOString());
    return res.status(200).json({ ok: true });
  } catch (error) {
    console.error('License database unreachable:', error);
    if (mayAlert()) {
      try {
        await alertSupport();
      } catch (alertError) {
        console.error('Could not send the alert:', alertError);
      }
    }
    return res.status(503).json({ ok: false });
  }
}
