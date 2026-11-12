import { useEffect, useState } from 'react';

// The Stripe webhook that issues the key usually lands within a second or two
// of the redirect, but not always before it. Poll for about half a minute.
const POLL_INTERVAL_MS = 2000;
const MAX_ATTEMPTS = 15;

const styles = {
  page: {
    fontFamily: 'Arial, sans-serif',
    maxWidth: '600px',
    margin: '80px auto',
    textAlign: 'center',
    padding: '0 20px',
  },
  heading: { color: '#16a34a', marginBottom: '16px' },
  lead: { fontSize: '18px', color: '#374151', marginBottom: '8px' },
  muted: { color: '#6b7280', marginBottom: '32px' },
  keyBox: {
    background: '#f3f4f6',
    padding: '20px',
    borderRadius: '8px',
    margin: '20px 0 12px',
    overflowWrap: 'anywhere',
  },
  key: { fontSize: '20px', fontWeight: 'bold', letterSpacing: '1px', color: '#111' },
  copy: {
    background: 'white',
    color: '#16a34a',
    border: '1px solid #16a34a',
    padding: '8px 16px',
    borderRadius: '8px',
    fontWeight: 'bold',
    cursor: 'pointer',
    marginBottom: '24px',
  },
  home: {
    background: '#16a34a',
    color: 'white',
    padding: '12px 24px',
    borderRadius: '8px',
    textDecoration: 'none',
    fontWeight: 'bold',
  },
};

export default function Success() {
  // 'loading' | 'ready' | 'unavailable'
  const [status, setStatus] = useState('loading');
  const [licenseKey, setLicenseKey] = useState(null);
  const [copied, setCopied] = useState(false);

  useEffect(() => {
    const sessionId = new URLSearchParams(window.location.search).get('session_id');
    if (!sessionId) {
      setStatus('unavailable');
      return undefined;
    }

    let cancelled = false;
    let timer;
    let attempts = 0;

    async function poll() {
      attempts += 1;
      try {
        const response = await fetch(
          `/api/session-license?session_id=${encodeURIComponent(sessionId)}`,
        );
        if (cancelled) return;
        if (response.ok) {
          const data = await response.json();
          if (cancelled) return;
          setLicenseKey(data.licenseKey);
          setStatus('ready');
          return;
        }
        if (response.status === 400) {
          setStatus('unavailable');
          return;
        }
      } catch {
        // Network hiccup: fall through and try again.
      }
      if (cancelled) return;
      if (attempts >= MAX_ATTEMPTS) {
        setStatus('unavailable');
        return;
      }
      timer = setTimeout(poll, POLL_INTERVAL_MS);
    }

    poll();
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, []);

  async function copyKey() {
    try {
      await navigator.clipboard.writeText(licenseKey);
      setCopied(true);
      setTimeout(() => setCopied(false), 2000);
    } catch {
      // Clipboard blocked: the key is still on screen to select by hand.
    }
  }

  return (
    <div style={styles.page}>
      <h1 style={styles.heading}>Payment Successful!</h1>

      {status === 'loading' && (
        <p style={styles.lead} role="status">
          Getting your StreamSalvage license key…
        </p>
      )}

      {status === 'ready' && (
        <>
          <p style={styles.lead}>Here is your StreamSalvage license key:</p>
          <div style={styles.keyBox}>
            <code style={styles.key} data-testid="license-key">
              {licenseKey}
            </code>
          </div>
          <button type="button" style={styles.copy} onClick={copyKey}>
            {copied ? 'Copied' : 'Copy key'}
          </button>
          <p style={styles.muted}>
            Enter it on the Export screen in StreamSalvage. We have also emailed it to you from
            support@streamsalvage.com, so check your spam folder if you do not see it.
          </p>
        </>
      )}

      {status === 'unavailable' && (
        <>
          <p style={styles.lead}>Your StreamSalvage license key is being sent to your email.</p>
          <p style={styles.muted}>
            Check your inbox and spam folder for an email from support@streamsalvage.com. If it
            has not arrived within 10 minutes, reply to your payment receipt or write to
            support@streamsalvage.com and we will send it right away.
          </p>
        </>
      )}

      <a href="/" style={styles.home}>
        Back to StreamSalvage
      </a>
    </div>
  );
}
