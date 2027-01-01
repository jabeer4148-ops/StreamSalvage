import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import vm from 'node:vm';

const PUBLIC = new URL('../public/', import.meta.url);
const read = (name) => fs.readFileSync(new URL(name, PUBLIC), 'utf8');
const SITE = 'https://www.streamsalvage.com/';
const pages = ['index.html', 'guides/fix-corrupted-obs-recording.html'];

const videoData = (page) =>
  [...read(page).matchAll(/<script type="application\/ld\+json">([\s\S]*?)<\/script>/g)]
    .map(([, json]) => JSON.parse(json))
    .find((data) => data['@type'] === 'VideoObject');

for (const page of pages) {
  test(`${page} offers the demo as a link that works without JavaScript`, () => {
    const [, id, target] = read(page).match(/<a class="demo-video" data-video="([\w-]{11})" href="https:\/\/youtu\.be\/([\w-]{11})"/);
    assert.equal(target, id);
    assert.match(read(page), /<script defer src="\/demo-video\.js"><\/script>/);
  });

  test(`${page} loads nothing from YouTube before the click`, () => {
    assert.doesNotMatch(read(page), /<iframe|(src|srcset|href)="https?:\/\/[^"]*(ytimg|youtube(-nocookie)?\.com)/);
  });

  test(`${page} describes the same video to search engines`, () => {
    const video = videoData(page);
    const [, id] = read(page).match(/data-video="([\w-]{11})"/);
    assert.equal(video.embedUrl, `https://www.youtube.com/embed/${id}`);
    assert.equal(video.duration, 'PT53S');
    assert.match(video.uploadDate, /^\d{4}-\d\d-\d\dT[\d:]+([+-]\d\d:\d\d|Z)$/);
    const poster = video.thumbnailUrl.replace(SITE, '');
    assert.ok(fs.existsSync(new URL(poster, PUBLIC)), poster);
    assert.ok(read(page).includes(`src="/${poster}"`), 'the picture on the page is the one described');
  });
}

// Runs the real script against just enough of a page to click the link.
function click(options = {}) {
  let onClick;
  const link = {
    dataset: { video: 'TUb5yrPieyA' },
    replaceWith: (player) => { link.replacedBy = player; },
  };
  const document = {
    addEventListener: (type, listener) => { onClick = listener; },
    createElement: (tag) => ({ tag, focus() { this.focused = true; } }),
  };
  vm.runInNewContext(read('demo-video.js'), { document });
  const event = {
    button: 0,
    target: { closest: () => (options.elsewhere ? null : link) },
    preventDefault: () => { event.stopped = true; },
    ...options,
  };
  onClick(event);
  return { link, event };
}

test('pressing play swaps the picture for the YouTube player', () => {
  const { link, event } = click();
  assert.equal(event.stopped, true);
  assert.equal(link.replacedBy.tag, 'iframe');
  assert.equal(link.replacedBy.src, 'https://www.youtube-nocookie.com/embed/TUb5yrPieyA?autoplay=1&rel=0');
  assert.match(link.replacedBy.allow, /autoplay/);
  assert.ok(link.replacedBy.title);
  assert.equal(link.replacedBy.focused, true);
});

test('opening the demo in a new tab, or clicking elsewhere, is left to the browser', () => {
  for (const options of [{ ctrlKey: true }, { metaKey: true }, { shiftKey: true }, { elsewhere: true }]) {
    const { link, event } = click(options);
    assert.equal(event.stopped, undefined);
    assert.equal(link.replacedBy, undefined);
  }
});
