import crypto from 'crypto';
import { Redis } from '@upstash/redis';
import { createDailyLimit, isSameSite } from '../../lib/rateLimit.js';
import { recordEventSafely } from '../../lib/stats.js';

// "Email me the download link", for visitors who are not at their Windows PC.
// It sends one email and keeps no mailing list: the address is used for that
// send only, and what is stored is a one-day hash that stops repeat sends.

export const config = {
  api: { bodyParser: { sizeLimit: '2kb' } },
};

const redis = new Redis({
  url: process.env.KV_REST_API_URL,
  token: process.env.KV_REST_API_TOKEN,
  retry: { retries: 0 },
});

const EMAIL = /^[^\s@]+@[^\s@]+\.[^\s@]{2,}$/;
const DOWNLOAD_URL = 'https://www.streamsalvage.com/?utm_source=email-link#download';

// Anyone can type any address into the form, so the allowance is small: this
// must not become a way to send mail to strangers or to use up the Brevo quota.
const allowSend = createDailyLimit(30);

async function sendDownloadEmail(email) {
  const response = await fetch('https://api.brevo.com/v3/smtp/email', {
    method: 'POST',
    headers: {
      'Content-Type': 'application/json',
      'api-key': process.env.BREVO_API_KEY,
    },
    body: JSON.stringify({
      sender: { name: 'StreamSalvage', email: 'support@streamsalvage.com' },
      to: [{ email }],
      subject: 'Your StreamSalvage download link',
      htmlContent: `
        <div style="font-family: Arial, sans-serif; max-width: 600px; margin: 0 auto;">
          <h2 style="color: #16a34a;">StreamSalvage for Windows</h2>
          <p>You asked us to send you this link so you can repair your recording on a Windows PC.</p>
          <p style="margin: 24px 0;">
            <a href="${DOWNLOAD_URL}" style="background: #16a34a; color: white; padding: 12px 24px; border-radius: 8px; text-decoration: none; font-weight: bold;">Download StreamSalvage</a>
          </p>
          <p>Open this email on your Windows PC, download the app, and preview the repair for free. Exporting the full repaired file costs $29, once.</p>
          <p>Copy your broken recording to that PC first. Do not record over it or delete it.</p>
          <hr style="margin: 30px 0; border: none; border-top: 1px solid #e5e7eb;" />
          <p style="color: #6b7280; font-size: 12px;">You are getting this one email because this address was entered at streamsalvage.com. We have not added you to any list. If that was not you, ignore it.</p>
        </div>
      `,
    }),
  });

  if (!response.ok) {
    throw new Error(`Brevo error: ${await response.text()}`);
  }
}

export default async function handler(req, res) {
  if (req.method !== 'POST') {
    return res.status(405).json({ error: 'Method not allowed' });
  }
  if (!isSameSite(req)) {
    return res.status(403).json({ error: 'Forbidden' });
  }

  const { email: rawEmail, website } = req.body || {};

  // "website" is a field people never see. Only a bot fills it in; tell it
  // everything went fine and do nothing.
  if (website) {
    return res.status(200).json({ ok: true });
  }

  const email = typeof rawEmail === 'string' ? rawEmail.trim().toLowerCase() : '';
  if (email.length > 254 || !EMAIL.test(email) || email.split('@').length !== 2) {
    return res.status(400).json({ error: 'Enter a valid email address' });
  }

  if (!allowSend()) {
    return res.status(429).json({ error: 'Too many requests. Try again tomorrow.' });
  }

  const sentKey = `emaillink:${crypto.createHash('sha256').update(email).digest('hex').slice(0, 32)}`;

  try {
    const firstToday = await redis.set(sentKey, '1', { nx: true, ex: 86400 });
    if (!firstToday) {
      // Already sent today. Same answer, so the form does not reveal anything.
      return res.status(200).json({ ok: true });
    }
  } catch (error) {
    console.error('Email-link dedupe error:', error);
    return res.status(502).json({ error: 'Could not send right now. Try again.' });
  }

  try {
    await sendDownloadEmail(email);
  } catch (error) {
    console.error('Email-link send failed:', error);
    await redis.del(sentKey).catch(() => {});
    return res.status(502).json({ error: 'Could not send right now. Try again.' });
  }

  await recordEventSafely({ event: 'email_link' });
  return res.status(200).json({ ok: true });
}
