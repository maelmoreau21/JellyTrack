import assert from 'node:assert/strict';
import { readdir, readFile } from 'node:fs/promises';
import { playMethod } from '../src/lib/components/playback/method.ts';
import { createAPI } from '../src/lib/runtime/api.ts';
import { createI18n } from '../src/lib/runtime/i18n.ts';
import { createUtils } from '../src/lib/runtime/utils.js';

// Exercise the extracted client without any network or real credentials.
const originalFetch = globalThis.fetch;
const state = { locale: 'fr', user: { csrfToken: 'fixture-token' }, pageController: new AbortController() };
let updates = 0;
const destinations = [];
const api = createAPI(state, () => updates++, path => destinations.push(path));
let checks = 0;
try {
  let request;
  globalThis.fetch = async (url, options) => { request = { url, options }; return Response.json({ ok: true }); };
  await api.request('/api/fixture', { method: 'post', headers: new Headers({ 'X-Fixture': 'preserved' }), body: { id: 'server-a' } });
  assert.equal(request.options.headers.get('X-CSRF-Token'), 'fixture-token');
  assert.equal(request.options.headers.get('X-Fixture'), 'preserved');
  assert.equal(request.options.headers.get('Content-Type'), 'application/json');
  assert.deepEqual(JSON.parse(request.options.body), { id: 'server-a' }); checks++;

  const form = new FormData(); form.set('name', 'fixture');
  for (const body of [form, new Blob(['fixture']), new ArrayBuffer(2), new Uint8Array([1, 2]), new URLSearchParams({ name: 'fixture' })]) {
    await api.request('/api/fixture', { method: 'PUT', body });
    assert.equal(request.options.body, body);
    assert.equal(request.options.headers.get('Content-Type'), null);
    assert.equal(request.options.headers.get('X-CSRF-Token'), 'fixture-token');
  } checks++;

  globalThis.fetch = async (_url, options) => {
    assert.notEqual(options.signal, state.pageController.signal);
    return new Promise((_resolve, reject) => {
      const abort = () => reject(new DOMException('Aborted', 'AbortError'));
      if (options.signal.aborted) abort(); else options.signal.addEventListener('abort', abort, { once: true });
    });
  };
  const pending = api.getJSON('/api/fixture');
  state.pageController.abort();
  await assert.rejects(pending, { name: 'AbortError' }); checks++;

  const explicit = new AbortController();
  globalThis.fetch = async (_url, options) => { assert.equal(options.signal.aborted, false); return Response.json({ ok: true }); };
  assert.deepEqual(await api.getJSON('/api/fixture', { signal: explicit.signal }), { ok: true }); checks++;

  globalThis.fetch = async () => Response.json({ error: 'fixture denied' }, { status: 401 });
  assert.equal((await api.request('/api/auth/me')).status, 401);
  assert.equal(updates, 0);
  await assert.rejects(api.request('/api/private'), /Session expirée/);
  assert.equal(state.user, null); assert.equal(updates, 1); assert.deepEqual(destinations, ['/login']); checks++;

  state.pageController = new AbortController();
  globalThis.fetch = async () => Response.json({ error: 'fixture forbidden' }, { status: 403 });
  await assert.rejects(api.getJSON('/api/private'), /fixture forbidden/);
  globalThis.fetch = async () => new Response('unavailable', { status: 503 });
  await assert.rejects(api.getJSON('/api/private'), /Erreur HTTP 503/); checks++;
  const originalSetTimeout = globalThis.setTimeout;
  try {
    globalThis.setTimeout = (callback, delay, ...args) => originalSetTimeout(callback, delay === 30000 ? 0 : delay, ...args);
    globalThis.fetch = async (_url, options) => new Promise((_resolve, reject) => {
      options.signal.addEventListener('abort', () => reject(new DOMException('Aborted', 'AbortError')), { once: true });
    });
    await assert.rejects(api.getJSON('/api/slow'), /Le serveur ne répond pas/); checks++;

    // Headers arrive at once but the JSON body stalls: the bound still applies.
    globalThis.fetch = async (_url, options) => new Response(new ReadableStream({
      start(stream) { options.signal.addEventListener('abort', () => stream.error(new DOMException('Aborted', 'AbortError')), { once: true }); },
    }), { status: 200, headers: { 'Content-Type': 'application/json' } });
    await assert.rejects(api.getJSON('/api/stalled-body'), /Le serveur ne répond pas/); checks++;

    // Mutations are bounded too, with their own longer delay.
    globalThis.setTimeout = (callback, delay, ...args) => originalSetTimeout(callback, delay === 120000 ? 0 : delay, ...args);
    globalThis.fetch = async (_url, options) => new Promise((_resolve, reject) => {
      options.signal.addEventListener('abort', () => reject(new DOMException('Aborted', 'AbortError')), { once: true });
    });
    await assert.rejects(api.postJSON('/api/slow-mutation', { id: 'x' }), /Le serveur ne répond pas/); checks++;

    // Whole-database work gets the server's own 30 minute limit.
    globalThis.setTimeout = (callback, delay, ...args) => originalSetTimeout(callback, delay === 1800000 ? 0 : delay, ...args);
    await assert.rejects(api.postJSON('/api/backup/auto/trigger', {}), /Le serveur ne répond pas/); checks++;
  } finally { globalThis.setTimeout = originalSetTimeout; }
  console.log(`PASS ${checks} runtime API contracts; no network requests`);
} finally { globalThis.fetch = originalFetch; }

// Counted texts take the plural form of their language, and the French one when they are borrowed.
const plays = {
  fr: { one: '{count} lecture', many: '{count} de lectures', other: '{count} lectures' },
  en: { one: '{count} play', other: '{count} plays' },
  ru: { one: '{count} просмотр', few: '{count} просмотра', many: '{count} просмотров', other: '{count} просмотра' },
};
const texts = (locale, own = { plays: plays[locale] }) =>
  createI18n({ locale, translations: own, fallbackTranslations: { plays: plays.fr, on: '{name} : {count}' } }, () => {}, () => {});
const plain = text => text.replace(/[\u00a0\u202f]/g, ' ');
assert.deepEqual([0, 1, 2, 1234].map(count => plain(texts('fr').tn('plays', count))), ['0 lecture', '1 lecture', '2 lectures', '1 234 lectures']);
assert.deepEqual([0, 1, 2].map(count => texts('en').tn('plays', count)), ['0 plays', '1 play', '2 plays']);
assert.deepEqual([1, 3, 5, 21].map(count => texts('ru').tn('plays', count)), ['1 просмотр', '3 просмотра', '5 просмотров', '21 просмотр']);
assert.equal(texts('en', {}).tn('plays', 0), '0 lecture');
assert.equal(texts('en', {}).tn('on', undefined, { name: 'Alice' }), 'Alice : 0');
assert.equal(texts('en', {}).tn('absent', 3), '');
console.log('PASS plural forms');

// One name, one explanation and one colour for each playback method, whatever its spelling.
const method = (value, media) => playMethod(key => key, value, media);
assert.deepEqual(['DirectPlay', 'direct play', 'DirectStream', 'Remux', 'Transcode', 'transcoding'].map(value => method(value).tone), ['success', 'success', 'info', 'info', 'warning', 'warning']);
assert.equal(method('Transcode').label, 'playback.transcode');
assert.equal(method('Transcode', { type: 'Movie', videoCodec: null }).label, 'playback.transcode');
assert.equal(method('Transcode', { type: 'Audio' }).label, 'playback.audioConversion');
assert.equal(method('Transcode', { type: 'Movie', videoCodec: 'copy' }).label, 'playback.audioConversion');
assert.equal(method('Transcode', { type: 'Movie', videoCodec: 'h264' }).label, 'playback.videoConversion');
assert.equal(method('DirectPlay', { type: 'Audio' }).label, 'playback.directPlay');
assert.deepEqual(['Download', 'Cast', '', null].map(value => method(value).label), ['logs.timeline.label.download', 'Cast', 'common.unknown', 'common.unknown']);
console.log('PASS playback methods');

const utils = locale => createUtils({ State: { locale } });
assert.deepEqual([132.4, 0, 0.5, 0.001].map(hours => plain(utils('fr').formatHours(hours))), ['132,4 h', '0 h', '30 min', '1 min']);
assert.equal(plain(utils('en').formatHours(132.4)), '132.4 h');
assert.deepEqual([0, 60, 7200, 10020].map(seconds => plain(utils('fr').formatSeconds(seconds))), ['0 min', '1 min', '2 h', '2 h 47 min']);
assert.equal(plain(utils('fr').formatSize(11.2 * 1024 ** 3)), '11,2 Go');
assert.equal(plain(utils('en').formatSize(11.2 * 1024 ** 3)), '11.2 GB');
assert.equal(plain(utils('fr').timeAgo(new Date(Date.now() - 47 * 60000))), 'il y a 47 min');
assert.equal(utils('fr').timeAgo(null), '');
console.log('PASS durations, sizes and dates');

// The Content-Security-Policy blocks style attributes: use a class, or a Svelte style:x
// directive for a computed value, which goes through the CSSOM.
const source = new URL('../src/', import.meta.url);
const styled = [];
for (const name of await readdir(source, { recursive: true })) {
  if (!/\.(js|ts|svelte|html)$/.test(name)) continue;
  (await readFile(new URL(name.replaceAll('\\', '/'), source), 'utf8')).split('\n').forEach((line, index) => {
    if (/\sstyle=["'{`]|setAttribute\(\s*["'`]style|<style[\s>]/.test(line)) styled.push(`${name}:${index + 1}`);
  });
}
assert.deepEqual(styled, [], 'style attributes are blocked by the CSP');
console.log('PASS no inline style in the sources');
