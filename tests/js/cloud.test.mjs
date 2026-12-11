// "Get token and key" (Midea cloud) on the setup screen: pure logic in ui/logic.js.
// Every account, password and id here is synthetic.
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

const UNSET = { midea_token: 'unset', midea_key: 'unset', tuya_access_id: 'unset', tuya_secret: 'unset' };
function form(midea) {
  return {
    region: 'https://openapi.tuyaus.com',
    midea: Object.assign({ name: 'Living room', host: '192.168.1.50', device_id: '20015998343868', token: '', key: '', cloud: false }, midea),
    tuya: { access_id: '', access_secret: '', hub_ids: '' },
    remotes: [],
  };
}

test('cloud: idle -> busy -> ready, one at a time, stale replies dropped', () => {
  let s = L.cloudInit();
  assert.equal(s.phase, 'idle');
  assert.equal(L.cloudReduce(s, { type: 'result', result: { id: 1, ok: true } }), s, 'reply while idle');
  s = L.cloudReduce(s, { type: 'start', id: 1 });
  assert.equal(s.phase, 'busy');
  assert.equal(L.cloudReduce(s, { type: 'start', id: 2 }), s, 'second start while busy');
  assert.equal(L.cloudReduce(s, { type: 'result', result: { id: 9, ok: true } }), s, 'other id');
  const ready = L.cloudReduce(s, { type: 'result', result: { id: 1, ok: true } });
  assert.equal(ready.phase, 'ready');
  assert.equal(L.cloudReady(ready), true);
  // Get them again from ready or failed.
  assert.equal(L.cloudReduce(ready, { type: 'start', id: 3 }).phase, 'busy');
});

test('cloud: errors keep the token and whether it came from the unit check', () => {
  const s = L.cloudReduce(L.cloudInit(), { type: 'start', id: 1 });
  const f = L.cloudReduce(s, { type: 'result', result: { id: 1, err: { code: 'unreachable', detail: 'connect_timeout' }, lan: true } });
  assert.equal(f.phase, 'failed');
  assert.deepEqual(plain(f.err), { code: 'unreachable', detail: 'connect_timeout' });
  assert.equal(f.lan, true);
  assert.equal(L.cloudReady(f), false);
  const t = L.cloudReduce(s, { type: 'timeout' });
  assert.equal(t.phase, 'failed');
  assert.equal(t.err.code, 'unreachable');
  assert.equal(L.cloudReduce(t, { type: 'result', result: { id: 1, ok: true } }), t, 'late reply after timeout');
});

test('cloud: reset (unit changed, saved, setup reopened, manual typed) forgets ready keys', () => {
  let s = L.cloudReduce(L.cloudReduce(L.cloudInit(), { type: 'start', id: 1 }), { type: 'result', result: { id: 1, ok: true } });
  s = L.cloudReduce(s, { type: 'reset' });
  assert.equal(s.phase, 'idle');
  // Reset while busy: the reply that follows is dropped.
  let b = L.cloudReduce(L.cloudInit(), { type: 'start', id: 5 });
  b = L.cloudReduce(b, { type: 'reset' });
  assert.equal(L.cloudReduce(b, { type: 'result', result: { id: 5, ok: true } }), b);
});

test('cloud request: no account by default (unit + region only), own account when typed', () => {
  const f = form({ host: ' 192.168.1.50 ', device_id: ' 20015998343868 ' });
  assert.deepEqual(plain(L.cloudRequest(f, {}, 6)), {
    type: 'midea_cloud_fetch', id: 6, host: '192.168.1.50', device_id: '20015998343868', region: 'DE',
  });
  assert.deepEqual(plain(L.cloudRequest(f, { region: 'DE', account: ' ', password: '' }, 8)), {
    type: 'midea_cloud_fetch', id: 8, host: '192.168.1.50', device_id: '20015998343868', region: 'DE',
  });
  const msg = L.cloudRequest(f, { region: 'US', account: ' someone@example.com ', password: ' pw with spaces ' }, 7);
  assert.deepEqual(plain(msg), {
    type: 'midea_cloud_fetch', id: 7, host: '192.168.1.50', device_id: '20015998343868', region: 'US',
    account: 'someone@example.com', password: ' pw with spaces ',
  });
});

test('cloud check: unit first; own-account fields both blank or both filled', () => {
  assert.deepEqual(plain(L.cloudCheck(form({ host: '' }), '', '')), { unit: 'need_unit' });
  assert.deepEqual(plain(L.cloudCheck(form({ device_id: 'x' }), 'a@example.com', 'pw')), { unit: 'need_unit' });
  assert.deepEqual(plain(L.cloudCheck(form({}), '  ', '')), {}, 'no account needed');
  assert.deepEqual(plain(L.cloudCheck(form({}), 'a@example.com', '')), { 'midea.cloud_password': 'midea_cloud_password_missing' });
  assert.deepEqual(plain(L.cloudCheck(form({}), '', 'pw')), { 'midea.cloud_account': 'midea_cloud_account_missing' });
  assert.deepEqual(plain(L.cloudCheck(form({}), 'a@example.com', 'pw')), {});
});

test('cloud state remembers whether the own account was used', () => {
  const s = L.cloudReduce(L.cloudInit(), { type: 'start', id: 1, own: true });
  assert.equal(s.own, true);
  assert.equal(L.cloudReduce(s, { type: 'result', result: { id: 1, err: { code: 'auth' } } }).own, true);
  assert.equal(L.cloudReduce(L.cloudInit(), { type: 'start', id: 2 }).own, false);
});

test('three-state secrets: ready cloud keys satisfy blank token/key, Save asks the host for them', () => {
  // Keychain empty, nothing typed, no cloud keys: token/key missing as before.
  const errs = L.validateForm(form({}), UNSET);
  assert.equal(errs['midea.token'], 'token_missing');
  assert.equal(errs['midea.key'], 'key_missing');
  // Cloud keys ready: blank is fine and Save carries the flag, never a value.
  assert.deepEqual(plain(L.validateForm(form({ cloud: true }), UNSET)), {});
  const req = L.buildSaveRequest(form({ cloud: true }));
  assert.equal(req.midea_cloud_keys, true);
  assert.deepEqual(plain(req.secrets), {});
  // Typed values win: no flag (the host refuses both together).
  const typed = L.buildSaveRequest(form({ cloud: true, token: 'a1'.repeat(64), key: 'b2'.repeat(32) }));
  assert.equal(typed.midea_cloud_keys, undefined);
  assert.equal(typed.secrets.midea_token, 'a1'.repeat(64));
  // Without cloud keys the request is unchanged.
  assert.equal(L.buildSaveRequest(form({})).midea_cloud_keys, undefined);
  // A typed value is still validated when cloud keys are ready.
  assert.equal(L.validateForm(form({ cloud: true, token: 'zz' }), UNSET)['midea.token'], 'token_not_hex');
  // Ready cloud keys excuse only the Midea token/key: other blank required fields still fail.
  const tuya = form({ cloud: true });
  tuya.remotes = [{ id: 'remote1', name: 'Bedroom', selected: true }];
  const te = L.validateForm(tuya, UNSET);
  assert.equal(te['tuya.access_id'], 'access_id_missing');
  assert.equal(te['tuya.access_secret'], 'access_secret_missing');
});

test('cloud message keys: detail first, LAN copy and LAN hints for the unit check, cloud hints otherwise', () => {
  const nf = L.cloudMessage({ code: 'remote', detail: 'midea_cloud_device_not_found' }, false, false);
  assert.equal(nf.keys[0], 'setup.cloud.default.midea_cloud_device_not_found', 'no-account copy first');
  const nfOwn = L.cloudMessage({ code: 'remote', detail: 'midea_cloud_device_not_found' }, false, true);
  assert.equal(nfOwn.keys[0], 'error.detail.midea_cloud_device_not_found');
  const wrong = L.cloudMessage({ code: 'auth', detail: 'midea_cloud_wrong_password' }, false, true);
  assert.deepEqual(plain(wrong.keys), ['error.detail.midea_cloud_wrong_password', 'setup.cloud.error.auth', 'setup.cloud.error.generic']);
  assert.equal(wrong.hint, null);
  const lan = L.cloudMessage({ code: 'unreachable', detail: 'connect_timeout' }, true);
  assert.deepEqual(plain(lan.keys), ['error.detail.connect_timeout', 'setup.cloud.error.lan']);
  assert.equal(lan.hint, 'error.hint.lan.connect_timeout');
  const net = L.cloudMessage({ code: 'unreachable', detail: 'dns_failed' }, false, true);
  assert.equal(net.keys[1], 'setup.cloud.error.unreachable');
  assert.equal(net.hint, 'error.hint.dns_failed');
  const vpn = L.cloudMessage({ code: 'unreachable', detail: 'no_route' }, false, true);
  assert.equal(vpn.hint, 'error.hint.cloud.no_route');
});

test('cloud detail tokens map to their fields', () => {
  assert.equal(L.fieldForDetail('midea_cloud_wrong_password'), 'midea.cloud_password');
  assert.equal(L.fieldForDetail('midea_cloud_password_missing'), 'midea.cloud_password');
  assert.equal(L.fieldForDetail('midea_cloud_unknown_account'), 'midea.cloud_account');
  assert.equal(L.fieldForDetail('midea_cloud_account_missing'), 'midea.cloud_account');
});

test('cloud cooldown: 30 s after wrong_password or rate_limited on the own account only', () => {
  const t0 = 1_000_000;
  const fail = (detail, own) => {
    const s = L.cloudReduce(L.cloudInit(), { type: 'start', id: 1, own: own, now: t0 });
    return L.cloudReduce(s, { type: 'result', now: t0, result: { id: 1, err: { code: 'auth', detail: detail } } });
  };
  const w = fail('midea_cloud_wrong_password', true);
  assert.equal(L.cloudCooldown(w, t0), 30);
  assert.equal(L.cloudCooldown(w, t0 + 29_001), 1);
  assert.equal(L.cloudCooldown(w, t0 + 30_000), 0);
  assert.equal(L.cloudReduce(w, { type: 'start', id: 2, own: true, now: t0 + 1000 }), w, 'own account blocked');
  assert.equal(L.cloudReduce(w, { type: 'start', id: 2, own: true, now: t0 + 30_000 }).phase, 'busy');
  assert.equal(L.cloudReduce(w, { type: 'start', id: 2, own: false, now: t0 + 1000 }).phase, 'busy', 'no-account path is not blocked');
  assert.equal(L.cloudCooldown(fail('midea_cloud_rate_limited', true), t0), 30);
  assert.equal(L.cloudCooldown(fail('midea_cloud_rate_limited', false), t0), 0, 'public account: nothing of the user to protect');
  assert.equal(L.cloudCooldown(fail('midea_cloud_unavailable', true), t0), 0);
  assert.equal(L.cloudCooldown(L.cloudInit(), t0), 0);
});

test('new password tokens map to the password field', () => {
  assert.equal(L.fieldForDetail('midea_cloud_password_unsupported'), 'midea.cloud_password');
  assert.equal(L.fieldForDetail('midea_cloud_password_too_long'), 'midea.cloud_password');
});

test('cloud region: Germany is the default in the picker, the request and the copy', () => {
  const html = fs.readFileSync(new URL('../../ui/index.html', import.meta.url), 'utf8');
  const select = html.slice(html.indexOf('id="f-cloud-region"'));
  const values = [...select.slice(0, select.indexOf('</select>')).matchAll(/<option value="(\w+)"/g)].map((m) => m[1]);
  assert.deepEqual(values, ['DE', 'US', 'KR'], 'the first option is the one selected');
  for (const tag of ['en', 'pt-BR']) {
    const loc = JSON.parse(fs.readFileSync(new URL(`../../locales/${tag}.json`, import.meta.url), 'utf8'));
    const marked = ['US', 'DE', 'KR'].filter((r) => /\(/.test(loc['setup.cloud.region.' + r]));
    assert.deepEqual(marked, ['DE'], tag);
    assert.ok(loc['setup.cloud.default.midea_cloud_rate_limited'], tag + ': default-path rate limit copy');
    // With the region fallback one click can be up to three sign-ins, and a budget stop can
    // leave a region untried: the copy must not claim "once" or "every region".
    assert.doesNotMatch(loc['setup.cloud.intro'], /\bonce\b|uma vez/, tag);
    assert.doesNotMatch(loc['setup.cloud.default.midea_cloud_rate_limited'], /every region|todas as regiões/, tag);
  }
  assert.equal(L.cloudMessage({ code: 'remote', detail: 'midea_cloud_rate_limited' }, false, false).keys[0],
    'setup.cloud.default.midea_cloud_rate_limited');
});
