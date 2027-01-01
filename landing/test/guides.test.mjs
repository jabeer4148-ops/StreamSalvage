import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';

const PUBLIC = new URL('../public/', import.meta.url);
const read = (name) => fs.readFileSync(new URL(name, PUBLIC), 'utf8');
const guides = fs
  .readdirSync(new URL('guides/', PUBLIC))
  .filter((name) => name.endsWith('.html') && name !== 'index.html')
  .map((name) => name.slice(0, -5));

test('every guide that offers the app says which recordings it can rebuild', () => {
  const silent = guides.filter((slug) => {
    const boxes = read(`guides/${slug}.html`).match(/<div class="cta-box">[\s\S]*?<\/div>/g) ?? [];
    return boxes.some((box) => !/H\.264/.test(box) || !/HEVC/.test(box));
  });
  assert.deepEqual(silent, []);
});

test('no page still says HEVC or AV1 cannot be rebuilt', () => {
  const stale = ['index.html', ...guides.map((slug) => `guides/${slug}.html`)].filter((page) =>
    /(HEVC|AV1)[^.<"]*(not supported|cannot rebuild)/.test(read(page)),
  );
  assert.deepEqual(stale, []);
});

test('the home page says which recordings can be rebuilt', () => {
  assert.match(read('index.html'), /H\.264, HEVC \(H\.265\) or AV1 video and AAC sound/);
});

test('the home page names the version it offers for download', () => {
  const page = read('index.html');
  const [, version] = page.match(/"softwareVersion": "([^"]+)"/);
  assert.ok(page.includes(`/releases/download/v${version}/StreamSalvage_${version}_x64-setup.exe`));
});

test('every guide is in the sitemap and the guide index', () => {
  const [sitemap, index] = [read('sitemap.xml'), read('guides/index.html')];
  assert.deepEqual(guides.filter((slug) => !sitemap.includes(`/guides/${slug}</loc>`)), []);
  assert.deepEqual(guides.filter((slug) => !index.includes(`href="/guides/${slug}"`)), []);
});

test('every link between guides leads somewhere', () => {
  for (const slug of [...guides, 'index']) {
    for (const [, target] of read(`guides/${slug}.html`).matchAll(/href="\/guides\/([^"#]+)"/g)) {
      assert.ok(guides.includes(target), `${slug} links to missing guide ${target}`);
    }
  }
});

test('structured data is valid JSON on every page', () => {
  for (const page of ['index.html', 'guides/index.html', ...guides.map((g) => `guides/${g}.html`)]) {
    for (const [, json] of read(page).matchAll(/<script type="application\/ld\+json">([\s\S]*?)<\/script>/g)) {
      assert.doesNotThrow(() => JSON.parse(json), page);
    }
  }
});

test('there is a guide for the OBS remux warning, titled with its exact words', () => {
  assert.ok(guides.includes('obs-recording-remuxed-file-may-be-incomplete'));
  const title = read('guides/obs-recording-remuxed-file-may-be-incomplete.html').match(/<title>([^<]*)/)[1];
  assert.match(title, /Recording Remuxed, but the File May Be Incomplete/);
});
