// A per-server-instance daily allowance that costs no Redis. It is not a hard
// ceiling (Vercel can run several instances, and they restart), but it removes
// the easy way to flood an endpoint.
const DAY_MS = 86400000;

export function createDailyLimit(maxPerDay) {
  let windowStart = 0;
  let count = 0;

  return function allow() {
    const now = Date.now();
    if (now < windowStart || now - windowStart >= DAY_MS) {
      windowStart = now;
      count = 0;
    }
    count += 1;
    return count <= maxPerDay;
  };
}

// True unless the browser says the request came from a different site.
export function isSameSite(req) {
  const origin = req.headers.origin;
  if (!origin) return true;
  try {
    return new URL(origin).host === req.headers.host;
  } catch {
    return false;
  }
}
