// First-party funnel counters. No cookies, no visitor ids, no IP addresses:
// each event only bumps daily totals in one Redis hash per day,
//   stats:YYYY-MM-DD  ->  { 'e:visit': 12, 'p:visit:/guides': 3, ... }
// Field prefixes: e = event total, p = by page, d = visits by device,
// r = visits by referring site, s = visits by utm_source.
//
// Kept deliberately small, because this Redis is shared with license
// validation and is billed per command: only the steps that decide a sale are
// recorded, a visit costs 4 commands, a click 2, a server event 1.
import { Redis } from '@upstash/redis';

// What the page script may report.
export const CLIENT_EVENTS = ['visit', 'download_click', 'buy_click'];
// Recorded by our own API routes only, so a visitor cannot fake them.
export const SERVER_EVENTS = ['checkout_created', 'purchase', 'email_link'];
// Funnel order, for reports.
export const FUNNEL = ['visit', 'download_click', 'buy_click', 'checkout_created', 'purchase'];

const TRACKING_TAG = '<script defer src="/t.js"></script>';

let client;
function statsRedis() {
  // No retries: counting must never hold up a checkout or a webhook. This
  // store is shared with license validation, which keeps its own client.
  client ??= new Redis({
    url: process.env.KV_REST_API_URL,
    token: process.env.KV_REST_API_TOKEN,
    retry: { retries: 0 },
  });
  return client;
}

const dayOf = (date) => date.toISOString().slice(0, 10);

// The day hashes carry no expiry: one is a few hundred bytes, and an EXPIRE
// on every event would be another billed command.
export async function recordEvent({ event, path, device, referrer, source }) {
  const key = `stats:${dayOf(new Date())}`;
  const pipeline = statsRedis().pipeline();
  pipeline.hincrby(key, `e:${event}`, 1);
  if (path) pipeline.hincrby(key, `p:${event}:${path}`, 1);
  if (device) pipeline.hincrby(key, `d:${event}:${device}`, 1);
  // Where the visit came from: a campaign tag if the link had one, else the site.
  if (source) pipeline.hincrby(key, `s:${source}`, 1);
  else if (referrer) pipeline.hincrby(key, `r:${referrer}`, 1);
  await pipeline.exec();
}

// For the checkout and webhook routes: a counting failure is logged, never thrown.
export async function recordEventSafely(fields) {
  try {
    await recordEvent(fields);
  } catch (error) {
    console.error('Stats error (ignored):', error);
  }
}

// Counters for the last `days` days, oldest first, plus their sum.
export async function readStats(days = 30) {
  const redis = statsRedis();
  const out = { days: [], totals: {} };
  for (let back = days - 1; back >= 0; back -= 1) {
    const day = dayOf(new Date(Date.now() - back * 86400000));
    const raw = (await redis.hgetall(`stats:${day}`)) || {};
    const counters = {};
    for (const [field, value] of Object.entries(raw)) {
      counters[field] = Number(value);
      out.totals[field] = (out.totals[field] || 0) + Number(value);
    }
    out.days.push({ day, counters });
  }
  return out;
}

// The landing pages are static HTML served by pages/[[...path]].js, so the
// tracking script is added there rather than pasted into every file.
export function injectTrackingScript(html) {
  if (html.includes(TRACKING_TAG)) return html;
  const at = html.lastIndexOf('</body>');
  if (at === -1) return html + TRACKING_TAG;
  return html.slice(0, at) + TRACKING_TAG + html.slice(at);
}
