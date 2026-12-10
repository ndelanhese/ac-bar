// R14 popover follow-ups and setup-screen logic (ui/logic.js, no DOM).
import test from 'node:test';
import assert from 'node:assert/strict';
import vm from 'node:vm';
import fs from 'node:fs';

function load() {
  const window = {};
  vm.runInNewContext(fs.readFileSync(new URL('../../ui/logic.js', import.meta.url), 'utf8'), { window, Intl });
  return window.acbarLogic;
}
const plain = (x) => JSON.parse(JSON.stringify(x));
const L = load();

const TOKEN = 'a1'.repeat(64);
const KEY = 'b2'.repeat(32);
const UNSET = { midea_token: 'unset', midea_key: 'unset', tuya_access_id: 'unset', tuya_secret: 'unset' };
const ok = { ok: { power: true, temp_c: 24, mode: 'cool', fan: 'auto', source: 'live' } };

// ---------- R14 ----------

test('R14.1 an inline error clears on a later successful state only', () => {
  const errors = { a: { err: { code: 'remote' }, seq: 3 }, b: { err: { code: 'remote' }, seq: 3 } };
  const views = [{ id: 'a', state: ok }, { id: 'b', state: { err: { code: 'unreachable' } } }];
  // Snapshot requested before the error (seq 3): keep it.
  assert.deepEqual(Object.keys(L.clearResolvedErrors(errors, views, 3)), ['a', 'b']);
  // Requested after the error: cleared for the healthy AC, kept for the failing one.
  assert.deepEqual(Object.keys(L.clearResolvedErrors(errors, views, 4)), ['b']);
});

test('R14.2 auth and setup_needed lead to Settings, others to Try again', () => {
  assert.equal(L.errorAction({ code: 'auth' }), 'settings');
  assert.equal(L.errorAction({ code: 'setup_needed' }), 'settings');
  assert.equal(L.errorAction({ code: 'remote' }), 'retry');
  assert.equal(L.errorAction({ code: 'unreachable' }), 'retry');
  assert.equal(L.errorAction(undefined), 'retry');
});

test('R14.3 flush sends pending temperatures at once and cancels their timers', () => {
  const sent = [];
  const timers = new Map();
  let id = 0;
  const d = L.createTempDebouncer((ac, v) => sent.push([ac, v]), {
    setTimer: (fn) => { timers.set(++id, fn); return id; },
    clearTimer: (h) => timers.delete(h),
  });
  d.push('a', 25);
  d.push('b', 19);
  d.flush();
  assert.deepEqual(sent, [['a', 25], ['b', 19]]);
  assert.equal(timers.size, 0);
  assert.deepEqual(plain(d.pending()), {});
  d.flush();
  assert.equal(sent.length, 2, 'second flush sends nothing');
});

test('R14.4 list state distinguishes loading, empty and list', () => {
  assert.equal(L.listState(null), 'loading');
  assert.equal(L.listState([]), 'empty');
  assert.equal(L.listState([{ id: 'a', state: ok }]), 'list');
});

test('R14.7 summary uses plural rules and locale digits', () => {
  const t = (k, p) => k + '|' + (p ? p.count + '/' + p.total : '');
  assert.equal(L.summaryText(t, 'en', 1, 3), 'app.summary_one|1/3');
  assert.equal(L.summaryText(t, 'en', 0, 3), 'app.summary_zero|0/3');
  assert.equal(L.summaryText(t, 'en', 2, 3), 'app.summary_other|2/3');
  // pt-BR: CLDR puts 0 and 1 in "one".
  // Same rule as the tray (Rust i18n::count_key): 0 has its own key in every locale
  // (pt-BR Intl.PluralRules would say "one": "0 de 3 ligado").
  assert.equal(L.summaryText(t, 'pt-BR', 0, 3), 'app.summary_zero|0/3');
  assert.equal(L.summaryText(t, 'pt-BR', 1, 3), 'app.summary_one|1/3');
  assert.equal(L.summaryText(t, 'ar-EG', 2, 3), 'app.summary_other|٢/٣');
  assert.equal(L.summaryText(t, 'en', 0, 0), '');
});

test('R14.8 constants live in one place', () => {
  assert.equal(L.MIN_TEMP, 16);
  assert.equal(L.MAX_TEMP, 30);
  assert.deepEqual(plain(L.FANS), ['auto', 'low', 'mid', 'high']);
});

// ---------- Setup ----------

test('hex validation: token 128 and key 64 hex chars, trimmed, any case', () => {
  const st = (set) => (set ? 'set' : 'unset');
  const v = (f, x, set) => L.validateField(f, x, { secrets: { midea_token: st(set), midea_key: st(set) } });
  assert.equal(v('midea.token', TOKEN), null);
  assert.equal(v('midea.token', '  ' + TOKEN.toUpperCase() + '\n'), null);
  assert.equal(v('midea.token', 'zz' + TOKEN.slice(2)), 'token_not_hex');
  assert.equal(v('midea.token', TOKEN.slice(1)), 'token_length');
  assert.equal(v('midea.token', ''), 'token_missing');
  assert.equal(v('midea.token', '', true), null, 'blank keeps the saved one');
  assert.equal(v('midea.key', KEY), null);
  assert.equal(v('midea.key', TOKEN), 'key_length');
});

test('field validation tokens match the Rust ones', () => {
  const v = (f, x) => L.validateField(f, x, { secrets: UNSET });
  assert.equal(v('midea.host', '192.168.1.50'), null);
  assert.equal(v('midea.host', 'fe80::1'), null);
  assert.equal(v('midea.host', '192.168.1.256'), 'host_invalid');
  assert.equal(v('midea.host', 'living.local'), 'host_invalid');
  assert.equal(v('midea.device_id', '151732605164864'), null);
  assert.equal(v('midea.device_id', '0'), 'device_id_invalid');
  assert.equal(v('midea.device_id', '12a'), 'device_id_invalid');
  assert.equal(v('midea.name', '  '), 'name_missing');
  assert.equal(v('midea.name', 'x'.repeat(65)), 'name_too_long');
  assert.equal(v('midea.name', 'Sala de estar'), null);
  assert.equal(v('tuya.access_id', 'abc def'), 'access_id_invalid');
  assert.equal(v('tuya.access_id', ''), 'access_id_missing');
  assert.equal(v('tuya.access_secret', ''), 'access_secret_missing');
  assert.equal(v('tuya.hub_ids', 'eb12, eb34'), null);
  assert.equal(v('tuya.hub_ids', '../x'), 'hub_id_invalid');
  assert.equal(v('tuya.hub_ids', ''), 'hub_id_invalid');
  assert.equal(v('tuya.hub_ids', 'a,b,c,d,e'), 'hub_id_invalid');
});

test('blank_secret_allowed_when_status_unknown_or_set', () => {
  // After a Keychain denial the host cannot tell: a blank field means "keep what is stored".
  for (const state of ['set', 'unknown']) {
    const secrets = { midea_token: state, midea_key: state, tuya_access_id: state, tuya_secret: state };
    for (const f of ['midea.token', 'midea.key', 'tuya.access_id', 'tuya.access_secret']) {
      assert.equal(L.validateField(f, '  ', { secrets }), null, f + ' ' + state);
    }
    const f = form({
      midea: { name: 'Living', host: '192.168.1.5', device_id: '151732605164864', token: '', key: '' },
      tuya: { access_id: '', access_secret: '', hub_ids: 'hubA' },
    });
    assert.deepEqual(plain(L.validateForm(f, secrets)), {}, state);
    // Sent blank (absent): the host keeps the stored value or answers with a typed error.
    assert.deepEqual(plain(L.buildSaveRequest(f)).secrets, {});
  }
  // No status yet (before the host answered) counts as unknown, never as unset.
  assert.equal(L.validateField('midea.token', '', { secrets: {} }), null);
  // A typed value is still checked whatever the status.
  assert.equal(L.validateField('midea.token', 'zz', { secrets: { midea_token: 'unknown' } }), 'token_not_hex');
});

test('blank_secret_rejected_only_when_unset', () => {
  const cases = [
    ['midea.token', 'midea_token', 'token_missing'],
    ['midea.key', 'midea_key', 'key_missing'],
    ['tuya.access_id', 'tuya_access_id', 'access_id_missing'],
    ['tuya.access_secret', 'tuya_secret', 'access_secret_missing'],
  ];
  for (const [field, key, token] of cases) {
    assert.equal(L.validateField(field, '', { secrets: { [key]: 'unset' } }), token);
    assert.equal(L.validateField(field, '', { secrets: { [key]: 'unknown' } }), null);
    assert.equal(L.validateField(field, '', { secrets: { [key]: 'set' } }), null);
  }
});

test('parseHubIds splits on commas/spaces and dedupes', () => {
  assert.deepEqual(plain(L.parseHubIds(' eb1, eb2 ,eb1  eb3 ')), ['eb1', 'eb2', 'eb3']);
  assert.deepEqual(plain(L.parseHubIds('')), []);
});

function form(over = {}) {
  return {
    region: 'https://openapi.tuyaus.com',
    midea: { name: 'Living', host: '192.168.1.5', device_id: '151732605164864', token: TOKEN, key: KEY },
    tuya: { access_id: 'id1', access_secret: 'sec1', hub_ids: 'hubA' },
    remotes: [
      { hub_id: 'hubA', id: 'r1', label: 'Philco', selected: true, name: 'Bedroom' },
      { hub_id: 'hubA', id: 'r2', label: 'TV', selected: false, name: '' },
    ],
    ...over,
  };
}

test('validateForm reports every invalid field and is empty for a good form', () => {
  assert.deepEqual(plain(L.validateForm(form(), {})), {});
  const bad = form({
    midea: { name: '', host: 'x', device_id: '1', token: 'zz', key: '' },
    remotes: [{ hub_id: 'hubA', id: 'r1', label: 'P', selected: true, name: '' }],
    tuya: { access_id: '', access_secret: 'sec', hub_ids: '' },
  });
  assert.deepEqual(plain(L.validateForm(bad, UNSET)), {
    'midea.name': 'name_missing',
    'midea.host': 'host_invalid',
    'midea.token': 'token_not_hex',
    'midea.key': 'key_missing',
    'tuya.access_id': 'access_id_missing',
    'remote:r1': 'name_missing',
  });
});

test('partial setup: an empty Midea section and no remotes are not validated', () => {
  const f = form({
    midea: { name: '', host: '', device_id: '', token: '', key: '' },
    tuya: { access_id: '', access_secret: '', hub_ids: '' },
    remotes: [],
  });
  assert.deepEqual(plain(L.validateForm(f, {})), {});
  const req = plain(L.buildSaveRequest(f));
  assert.equal(req.midea, undefined);
  assert.deepEqual(req.tuya, []);
});

test('buildSaveRequest sends only typed secrets and the selected remotes', () => {
  const req = plain(L.buildSaveRequest(form({
    tuya: { access_id: '', access_secret: '  sec1 ', hub_ids: 'hubA' },
  })));
  assert.deepEqual(req, {
    type: 'setup_save',
    tuya_base_url: 'https://openapi.tuyaus.com',
    midea: { name: 'Living', host: '192.168.1.5', device_id: '151732605164864' },
    tuya: [{ name: 'Bedroom', hub_id: 'hubA', remote_id: 'r1' }],
    secrets: { midea_token: TOKEN, midea_key: KEY, tuya_secret: 'sec1' },
  });
});

test('fieldForDetail maps Rust tokens back to fields', () => {
  assert.equal(L.fieldForDetail('token_length'), 'midea.token');
  assert.equal(L.fieldForDetail('host_invalid'), 'midea.host');
  assert.equal(L.fieldForDetail('access_secret_missing'), 'tuya.access_secret');
  assert.equal(L.fieldForDetail('hub_id_invalid'), 'tuya.hub_ids');
  assert.equal(L.fieldForDetail('no_storage_access'), null);
});

test('mergeRemotes keeps selections and names and tags hubs', () => {
  const current = [
    { hub_id: 'hubA', id: 'r1', label: 'r1', selected: true, name: 'Bedroom' },
    { hub_id: 'hubA', id: 'gone', label: 'gone', selected: true, name: 'Office' },
  ];
  const loaded = [
    { hub_id: 'hubA', id: 'r1', name: 'Philco' },
    { hub_id: 'hubB', id: 'r3', name: 'Samsung' },
  ];
  assert.deepEqual(plain(L.mergeRemotes(current, loaded)), [
    { hub_id: 'hubA', id: 'r1', label: 'Philco', selected: true, name: 'Bedroom' },
    { hub_id: 'hubB', id: 'r3', label: 'Samsung', selected: false, name: 'Samsung' },
    // A configured remote the hub no longer lists is kept (still selected) so saving never drops it silently.
    { hub_id: 'hubA', id: 'gone', label: 'gone', selected: true, name: 'Office' },
  ]);
});

test('remotesFromConfig and pluralKey', () => {
  const cfg = { tuya: [{ name: 'Bedroom', hub_id: 'h', remote_id: 'r1' }] };
  assert.deepEqual(plain(L.remotesFromConfig(cfg)), [
    { hub_id: 'h', id: 'r1', label: 'r1', selected: true, name: 'Bedroom' },
  ]);
  assert.equal(L.pluralKey('setup.remotes.found', 'en', 1), 'setup.remotes.found_one');
  assert.equal(L.pluralKey('setup.remotes.found', 'en', 3), 'setup.remotes.found_other');
});

test('errorKey knows the invalid code', () => {
  assert.equal(L.errorKey({ code: 'invalid' }), 'error.invalid');
});
