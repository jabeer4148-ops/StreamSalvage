import Stripe from 'stripe';
import { recordEventSafely } from '../../lib/stats.js';

const stripe = new Stripe(process.env.STRIPE_SECRET_KEY);

// Sales are paused: the license database is gone, so a buyer would pay and get
// no key. Set this to false, and restore the Buy button in public/index.html,
// only once keys can be issued and validated again.
const CHECKOUT_PAUSED = true;

export default async function handler(req, res) {
  if (req.method !== 'POST') {
    return res.status(405).json({ error: 'Method not allowed' });
  }

  if (CHECKOUT_PAUSED) {
    return res.status(503).json({ error: 'Purchases are temporarily unavailable' });
  }

  if (!process.env.STRIPE_PRICE_ID || process.env.STRIPE_PRICE_ID.includes('PLACEHOLDER')) {
    return res.status(500).json({ error: 'Stripe price is not configured' });
  }

  try {
    const origin = req.headers.origin || 'https://streamsalvage.com';
    const session = await stripe.checkout.sessions.create({
      payment_method_types: ['card'],
      line_items: [
        {
          price: process.env.STRIPE_PRICE_ID,
          quantity: 1,
        },
      ],
      mode: 'payment',
      // Card statements read "FENNROW* STREAMSALVAGE" (account prefix + this
      // suffix, 22-char limit). Account-level descriptor is shared with other
      // products, so the product name must come from here.
      payment_intent_data: {
        statement_descriptor_suffix: 'STREAMSALVAGE',
      },
      success_url: `${origin}/success/?session_id={CHECKOUT_SESSION_ID}`,
      cancel_url: `${origin}/#download`,
      metadata: {
        product: 'StreamSalvage',
      },
    });

    await recordEventSafely({ event: 'checkout_created' });

    return res.status(200).json({ url: session.url });
  } catch (error) {
    console.error('Stripe error:', error);
    return res.status(500).json({ error: error.message });
  }
}
