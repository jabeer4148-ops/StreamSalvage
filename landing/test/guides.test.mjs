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

const pages = ['index.html', 'guides/index.html', ...guides.map((slug) => `guides/${slug}.html`)];
const plain = (html) =>
  html
    .replace(/<[^>]+>/g, '')
    .replace(/&amp;/g, '&')
    .replace(/&quot;|['"“”]/g, '')
    .replace(/\s+/g, ' ')
    .trim();

test('no page understates untrunc: it has a ready-made Windows version with a window', () => {
  const wrong = pages.filter((page) =>
    /unmaintained|no longer actively|have to (compile|build)|often needs compiling|Compile from source/i.test(read(page)),
  );
  assert.deepEqual(wrong, []);
  assert.match(read('guides/untrunc-alternative.html'), /github\.com\/anthwlock\/untrunc\/releases/);
});

test('no page says only PC recordings were tested', () => {
  assert.deepEqual(pages.filter((page) => /only (been tested on )?PC recordings/.test(read(page))), []);
});

test('the GoPro guides say which cameras were tested and what was not', () => {
  for (const slug of ['gopro-battery-died-recover-footage', 'repair-corrupted-gopro-video']) {
    const box = read(`guides/${slug}.html`).match(/<div class="cta-box">[\s\S]*?<\/div>/)[0];
    assert.match(box, /Hero5 to Hero8/, slug);
    assert.match(box, /HEVC GoPro files and newer models have not been tested/, slug);
  }
});

test('the home page lists what was tested, and warns about empty files', () => {
  const table = read('index.html').match(/<table aria-label="Recordings tested[\s\S]*?<\/table>/)[0];
  for (const name of ['OBS Studio', 'GoPro', 'DJI', 'Phones', 'Not supported yet']) assert.ok(table.includes(name), name);
  assert.match(read('index.html'), /mostly empty/);
});

test('the answers given to search engines are the ones shown on the page', () => {
  for (const page of pages) {
    const shown = plain(read(page).replace(/<script[\s\S]*?<\/script>/g, ''));
    for (const [, json] of read(page).matchAll(/<script type="application\/ld\+json">([\s\S]*?)<\/script>/g)) {
      for (const { name, acceptedAnswer } of JSON.parse(json).mainEntity ?? []) {
        assert.ok(shown.includes(plain(name)), `${page}: question "${name}"`);
        assert.ok(shown.includes(plain(acceptedAnswer.text)), `${page}: answer to "${name}"`);
      }
    }
  }
});

test('search titles and descriptions are not cut off', () => {
  const long = pages.filter((page) => {
    const [, title] = read(page).match(/<title>([^<]*)/);
    return plain(title).length > 70;
  });
  assert.deepEqual(long, []);
});

test('every guide is linked from at least three other pages, so Google finds it', () => {
  const few = guides.filter(
    (slug) =>
      pages.filter(
        (page) => page !== 'guides/index.html' && page !== `guides/${slug}.html` && new RegExp(`href="/guides/${slug}["#]`).test(read(page)),
      ).length < 3,
  );
  assert.deepEqual(few, []);
});

test('the home page links to every guide, because Google skips pages it finds only deep in the site', () => {
  const home = read('index.html');
  assert.deepEqual(guides.filter((slug) => !home.includes(`href="/guides/${slug}"`)), []);
});

test('llms.txt gives AI assistants the same version and price as the home page, and links that exist', () => {
  const facts = read('llms.txt');
  const [, version] = read('index.html').match(/"softwareVersion": "([\d.]+)"/);
  assert.ok(facts.includes(`Version: ${version}`));
  assert.match(facts, /\$29 once/);
  assert.match(facts, /H\.264, HEVC \(H\.265\) and AV1/);
  for (const [, slug] of facts.matchAll(/streamsalvage\.com\/guides\/([a-z0-9-]+)/g)) assert.ok(guides.includes(slug), slug);
});
