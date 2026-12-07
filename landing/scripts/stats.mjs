// Funnel report from the first-party counters (see lib/stats.js).
//   npm run stats          last 30 days
//   npm run stats -- 7     last 7 days
// Reads KV_REST_API_URL / KV_REST_API_TOKEN from the environment, or from
// landing/.env when they are not set.
import fs from 'node:fs';

if (!process.env.KV_REST_API_URL) {
  const envFile = new URL('../.env', import.meta.url);
  if (fs.existsSync(envFile)) {
    for (const line of fs.readFileSync(envFile, 'utf8').split(/\r?\n/)) {
      const match = line.match(/^([A-Z0-9_]+)=(.*)$/);
      if (match && !(match[1] in process.env)) {
        process.env[match[1]] = match[2].trim().replace(/^["']|["']$/g, '');
      }
    }
  }
}

const { readStats, FUNNEL } = await import('../lib/stats.js');

const days = Number(process.argv[2]) || 30;
const { totals, days: perDay } = await readStats(days);

const LABELS = {
  visit: 'Visits',
  download_click: 'Installer download clicks',
  buy_click: 'Buy button clicks',
  checkout_created: 'Stripe checkouts opened',
  purchase: 'Purchases',
};

function section(title, rows) {
  console.log(`\n${title}`);
  if (rows.length === 0) {
    console.log('  (none)');
    return;
  }
  const width = Math.max(...rows.map(([label]) => label.length));
  for (const [label, count] of rows) {
    console.log(`  ${label.padEnd(width)}  ${String(count).padStart(6)}`);
  }
}

// Fields look like "<prefix>:<event>:<value>" (p, d) or "<prefix>:<value>" (r, s).
function breakdown(prefix, event) {
  const start = event ? `${prefix}:${event}:` : `${prefix}:`;
  return Object.entries(totals)
    .filter(([field]) => field.startsWith(start))
    .map(([field, count]) => [field.slice(start.length), count])
    .sort((a, b) => b[1] - a[1])
    .slice(0, 15);
}

const recorded = perDay.filter((d) => Object.keys(d.counters).length > 0);
console.log(`StreamSalvage funnel, last ${days} days (${recorded.length} with data)`);

section('Funnel', FUNNEL.map((event) => [LABELS[event], totals[`e:${event}`] || 0]));
section('Outside the funnel', [['Emailed themselves the download link', totals['e:email_link'] || 0]]);
section('Visits by landing page', breakdown('p', 'visit'));
section('Download clicks by page', breakdown('p', 'download_click'));
section('Buy clicks by page', breakdown('p', 'buy_click'));
section('Visits by device', breakdown('d', 'visit'));
section('Visits by referring site', breakdown('r'));
section('Visits by utm_source', breakdown('s'));
section(
  'Visits per day',
  recorded.map((d) => [d.day, d.counters['e:visit'] || 0]),
);
