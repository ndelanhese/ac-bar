import test from 'node:test';
import assert from 'node:assert/strict';
import vm from 'node:vm';
import fs from 'node:fs';

function load() {
  const window = {};
  vm.runInNewContext(fs.readFileSync(new URL('../../ui/i18n.js', import.meta.url), 'utf8'), { window, Intl });
  return window.i18n;
}

const en = { a: 'Hello {name}', only_en: 'English only', 'status.just_now': 'just now' };
const pt = { a: 'Olá {name}', 'status.just_now': 'agora mesmo' };

test('t: dict, then fallback, then key; substitutes params', () => {
  const i = load();
  i.init('pt-BR', pt, en);
  assert.equal(i.t('a', { name: 'Ana' }), 'Olá Ana');
  assert.equal(i.t('only_en'), 'English only');
  assert.equal(i.t('missing.key'), 'missing.key');
});

test('formatTemp: integer plus degree sign', () => {
  const i = load();
  i.init('en', en, en);
  assert.equal(i.formatTemp(24), '24°');
  assert.equal(i.formatTemp(23.6), '24°');
});

test('formatRelativeTime: just now, minutes, hours, days', () => {
  const i = load();
  i.init('en', en, en);
  const now = Math.floor(Date.now() / 1000);
  assert.equal(i.formatRelativeTime(now - 10), 'just now');
  assert.equal(i.formatRelativeTime(now - 180), '3 minutes ago');
  assert.equal(i.formatRelativeTime(now - 7200), '2 hours ago');
  assert.equal(i.formatRelativeTime(now - 86400), 'yesterday');
  i.init('pt-BR', pt, en);
  assert.equal(i.formatRelativeTime(now - 10), 'agora mesmo');
});

test('applyDom fills text and attributes', () => {
  const i = load();
  i.init('en', en, en);
  const mk = (attrs) => ({
    textContent: '',
    attrs: {},
    getAttribute: (n) => attrs[n],
    setAttribute(n, v) { this.attrs[n] = v; },
  });
  const a = mk({ 'data-i18n': 'only_en' });
  const b = mk({ 'data-i18n-aria-label': 'only_en', 'data-i18n-title': 'a', 'data-i18n-placeholder': 'missing' });
  const sel = {
    '[data-i18n]': [a],
    '[data-i18n-aria-label]': [b],
    '[data-i18n-title]': [b],
    '[data-i18n-placeholder]': [b],
  };
  i.applyDom({ querySelectorAll: (s) => sel[s] || [] });
  assert.equal(a.textContent, 'English only');
  assert.equal(b.attrs['aria-label'], 'English only');
  assert.equal(b.attrs.title, 'Hello {name}');
  assert.equal(b.attrs.placeholder, 'missing');
});
