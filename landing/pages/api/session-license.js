import { Redis } from '@upstash/redis';

const redis = new Redis({
  url: process.env.KV_REST_API_URL,
  token: process.env.KV_REST_API_TOKEN,
});

// Lets the success page show the buyer their key, so a lost or delayed email
// does not leave a paying customer without one. The Checkout Session id is a
// long random value Stripe only ever puts in the buyer's own redirect URL, so
// holding it is treated as proof of purchase.
const SESSION_ID = /^cs_(test|live)_[A-Za-z0-9]{10,200}$/;

export default async function handler(req, res) {
  if (req.method !== 'GET') {
    return res.status(405).json({ error: 'Method not allowed' });
  }

  const sessionId = req.query?.session_id;
  if (typeof sessionId !== 'string' || !SESSION_ID.test(sessionId)) {
    return res.status(400).json({ error: 'Invalid session id' });
  }

  try {
    const licenseKey = await redis.get(`session:${sessionId}`);
    if (!licenseKey) {
      // Not an error: the webhook may simply not have run yet. The page polls.
      return res.status(404).json({ pending: true });
    }
    return res.status(200).json({ licenseKey });
  } catch (error) {
    console.error('Session license lookup error:', error);
    return res.status(500).json({ error: 'Server error' });
  }
}
