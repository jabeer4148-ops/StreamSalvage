import { createDailyLimit, isSameSite } from '../../lib/rateLimit.js';
import { CLIENT_EVENTS, recordEvent } from '../../lib/stats.js';

export const config = {
  api: { bodyParser: { sizeLimit: '2kb' } },
};

// Everything that ends up in a counter name is checked against a strict
// pattern, so a caller cannot invent unlimited counters.
const PAGE = /^\/(guides(\/[a-z0-9-]{1,80})?|success)?$/;
const HOST = /^[a-z0-9.-]{1,60}$/;
const SOURCE = /^[a-z0-9_-]{1,30}$/;
const BOT = /bot|crawl|spider|slurp|headless|lighthouse|facebookexternalhit|preview|monitor|curl|wget|python|http-client/i;

// A flood of fake events must not burn through the Redis quota that license
// validation depends on: each server instance records at most 500 events a day
// (about 2,000 commands) and silently drops the rest. Real traffic is nowhere
// near it; raise it if that ever changes.
const underRateLimit = createDailyLimit(500);

function deviceOf(userAgent) {
  if (/iPad|Tablet|Android(?!.*Mobile)/i.test(userAgent)) return 'tablet';
  if (/Mobi|iPhone|Android/i.test(userAgent)) return 'mobile';
  return 'desktop';
}

export default async function handler(req, res) {
  if (req.method !== 'POST') {
    return res.status(405).json({ error: 'Method not allowed' });
  }
  if (!isSameSite(req)) {
    return res.status(403).json({ error: 'Forbidden' });
  }

  let body = req.body;
  if (typeof body === 'string') {
    try {
      body = JSON.parse(body);
    } catch {
      body = null;
    }
  }
  const { event, path, referrer, source } = body || {};

  if (!CLIENT_EVENTS.includes(event) || typeof path !== 'string' || !PAGE.test(path)) {
    return res.status(400).json({ error: 'Invalid event' });
  }

  const userAgent = String(req.headers['user-agent'] || '');
  if (!userAgent || BOT.test(userAgent) || !underRateLimit()) {
    return res.status(204).end();
  }

  const isVisit = event === 'visit';

  try {
    await recordEvent({
      event,
      path,
      device: isVisit ? deviceOf(userAgent) : undefined,
      referrer: isVisit && typeof referrer === 'string' && HOST.test(referrer) ? referrer : undefined,
      source: isVisit && typeof source === 'string' && SOURCE.test(source) ? source : undefined,
    });
  } catch (error) {
    console.error('Track error:', error);
  }

  return res.status(204).end();
}
