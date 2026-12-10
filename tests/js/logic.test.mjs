import test from 'node:test';
import assert from 'node:assert/strict';
import vm from 'node:vm';
import fs from 'node:fs';

function load() {
  const window = {};
  vm.runInNewContext(fs.readFileSync(new URL('../../ui/logic.js', import.meta.url), 'utf8'), { window });
  return window.acbarLogic;
}

// Manual clock: setTimer/clearTimer are injected so the debounce is deterministic.
function fakeClock() {
  let now = 0;
  let id = 0;
  const timers = new Map();
  return {
    setTimer(fn, ms) { timers.set(++id, { fn, at: now + ms }); return id; },
    clearTimer(h) { timers.delete(h); },
    advance(ms) {
      now += ms;
      for (const [h, t] of [...timers]) {
        if (t.at <= now) { timers.delete(h); t.fn(); }
      }
    },
  };
}

// Objects built inside the vm realm have a foreign prototype; compare their JSON shape.
const plain = (x) => JSON.parse(JSON.stringify(x));

const ok = (over = {}) => ({
  power: true, temp_c: 24, mode: 'cool', fan: 'auto', source: 'live', ...over,
});
const view = (id, state) => ({ id, name: id, kind: 'midea', state });

test('clampTemp keeps 16..30 at both bounds', () => {
  const L = load();
  assert.equal(L.clampTemp(10), 16);
  assert.equal(L.clampTemp(16), 16);
  assert.equal(L.clampTemp(23), 23);
  assert.equal(L.clampTemp(30), 30);
  assert.equal(L.clampTemp(31), 30);
});

test('10 rapid clicks emit exactly one set_temp with the final clamped value', () => {
  const L = load();
  const clock = fakeClock();
  const sent = [];
  const deb = L.createTempDebouncer((ac, v) => sent.push(L.commandMessage(ac, { set_temp: v })), {
    delay: 400, setTimer: clock.setTimer, clearTimer: clock.clearTimer,
  });
  let t = 24;
  for (let i = 0; i < 10; i++) {
    t = L.clampTemp(t + 1);
    deb.push('living', t);
    clock.advance(100); // 10 clicks over 1 s, each inside the previous window
  }
  assert.equal(sent.length, 0, 'nothing sent while clicking');
  assert.equal(deb.pending().living, 30, 'optimistic value is the clamped one');
  clock.advance(400);
  assert.deepEqual(plain(sent), [{ type: 'command', ac: 'living', cmd: { set_temp: 30 } }]);
  assert.equal(deb.pending().living, undefined, 'pending cleared after send');
});

test('debounce is per AC', () => {
  const L = load();
  const clock = fakeClock();
  const sent = [];
  const deb = L.createTempDebouncer((ac, v) => sent.push([ac, v]), clock);
  deb.push('a', 20);
  deb.push('b', 18);
  deb.push('a', 21);
  clock.advance(400);
  assert.deepEqual(sent.sort(), [['a', 21], ['b', 18]]);
});

test('clamping at the lower bound', () => {
  const L = load();
  let t = 17;
  for (let i = 0; i < 5; i++) t = L.clampTemp(t - 1);
  assert.equal(t, 16);
});

test('state update during the debounce window keeps the optimistic temperature', () => {
  const L = load();
  const clock = fakeClock();
  const deb = L.createTempDebouncer(() => {}, clock);
  deb.push('living', 27);
  const fromHost = [view('living', { ok: ok({ temp_c: 24 }) }), view('office', { ok: ok({ temp_c: 20 }) })];
  const shown = L.overlayViews(fromHost, deb.pending());
  assert.equal(shown[0].state.ok.temp_c, 27);
  assert.equal(shown[1].state.ok.temp_c, 20);
  assert.equal(fromHost[0].state.ok.temp_c, 24, 'input not mutated');
  clock.advance(400);
  assert.equal(L.overlayViews(fromHost, deb.pending())[0].state.ok.temp_c, 24, 'host wins once sent');
});

test('overlay ignores error rows', () => {
  const L = load();
  const v = [view('x', { err: { code: 'unreachable' } })];
  assert.deepEqual(plain(L.overlayViews(v, { x: 20 })), v);
});

test('applyCommand is optimistic and clamps', () => {
  const L = load();
  const s = ok();
  assert.equal(L.applyCommand(s, { set_power: false }).power, false);
  assert.equal(L.applyCommand(s, { set_temp: 99 }).temp_c, 30);
  assert.equal(L.applyCommand(s, { set_mode: 'heat' }).mode, 'heat');
  assert.equal(L.applyCommand(s, { set_fan: 'high' }).fan, 'high');
  assert.equal(s.power, true, 'input not mutated');
});

test('sentAt: live and at_unix 0 hide the badge', () => {
  const L = load();
  assert.equal(L.sentAt(ok()), null);
  assert.equal(L.sentAt(ok({ source: { last_sent: { at_unix: 0 } } })), null);
  assert.equal(L.sentAt(ok({ source: { last_sent: { at_unix: 1700000000 } } })), 1700000000);
});

test('rowVariant maps states to row variants', () => {
  const L = load();
  assert.equal(L.rowVariant(view('a', { ok: ok() })), 'ok');
  assert.equal(L.rowVariant(view('a', { err: { code: 'setup_needed', detail: 'no_driver' } })), 'setup');
  assert.equal(L.rowVariant(view('a', { err: { code: 'unreachable' } })), 'unreachable');
  assert.equal(L.rowVariant(view('a', { err: { code: 'auth' } })), 'error');
  assert.equal(L.rowVariant(view('a', { err: { code: 'remote' } })), 'error');
});

test('errorKey falls back to error.unknown for unknown codes', () => {
  const L = load();
  assert.equal(L.errorKey({ code: 'auth' }), 'error.auth');
  assert.equal(L.errorKey({ code: 'weird' }), 'error.unknown');
  assert.equal(L.errorKey(undefined), 'error.unknown');
});

test('[RF 6] hintKey maps network tokens to error.hint.<token>, else null', () => {
  const L = load();
  for (const t of ['no_route', 'connect_timeout', 'connection_refused', 'tls_untrusted', 'proxy_blocked', 'dns_failed']) {
    assert.equal(L.hintKey({ code: 'unreachable', detail: t }), 'error.hint.' + t);
  }
  assert.equal(L.hintKey({ code: 'unreachable', detail: 'timeout' }), null);
  assert.equal(L.hintKey({ code: 'unreachable' }), null);
  assert.equal(L.hintKey({ code: 'auth', detail: '1004: sign invalid' }), null);
  assert.equal(L.hintKey(undefined), null);
});

test('[RF 6] hintKey picks the lan/cloud variant by AC kind, neutral otherwise', () => {
  const L = load();
  for (const t of ['no_route', 'connect_timeout', 'connection_refused']) {
    const err = { code: 'unreachable', detail: t };
    assert.equal(L.hintKey(err, 'midea'), 'error.hint.lan.' + t);
    assert.equal(L.hintKey(err, 'tuya_ir'), 'error.hint.cloud.' + t);
    assert.equal(L.hintKey(err, 'something_else'), 'error.hint.' + t);
    assert.equal(L.hintKey(err), 'error.hint.' + t);
  }
  // Cloud-only tokens keep a single key whatever the kind.
  for (const t of ['tls_untrusted', 'proxy_blocked', 'dns_failed']) {
    assert.equal(L.hintKey({ code: 'unreachable', detail: t }, 'tuya_ir'), 'error.hint.' + t);
    assert.equal(L.hintKey({ code: 'unreachable', detail: t }, 'midea'), 'error.hint.' + t);
  }
});

test('clock_skew (Tuya 1013) hints at the date and time, for any kind, and keeps Retry', () => {
  const L = load();
  const err = { code: 'remote', detail: 'clock_skew' };
  for (const kind of ['tuya_ir', 'midea', undefined]) assert.equal(L.hintKey(err, kind), 'error.hint.clock_skew');
  assert.equal(L.errorAction(err), 'retry');
});

test('[RF 6] errorAnnouncement appends the hint to the error', () => {
  const L = load();
  const t = (k) => '<' + k + '>';
  assert.equal(L.errorAnnouncement({ code: 'unreachable', detail: 'no_route' }, 'midea', t),
    '<error.unreachable> <error.hint.lan.no_route>');
  assert.equal(L.errorAnnouncement({ code: 'auth' }, 'midea', t), '<error.auth>');
});

test('[RF 6] every UI hint token has copy in both locales', () => {
  const L = load();
  for (const loc of ['en', 'pt-BR']) {
    const m = JSON.parse(fs.readFileSync(new URL('../../locales/' + loc + '.json', import.meta.url), 'utf8'));
    for (const t of L.HINT_TOKENS) assert.ok(m['error.hint.' + t], loc + ' lacks error.hint.' + t);
    for (const t of L.PER_KIND_HINT_TOKENS) {
      for (const side of ['lan', 'cloud']) assert.ok(m['error.hint.' + side + '.' + t], loc + ' lacks ' + side + ' ' + t);
    }
  }
});

test('height reporter coalesces per frame, rounds up and skips unchanged heights', () => {
  const L = load();
  const frames = [];
  const sent = [];
  const rep = L.createHeightReporter((msg) => sent.push(msg), { raf: (fn) => frames.push(fn) });
  const flush = () => frames.splice(0).forEach((fn) => fn());
  rep.report(233.2);
  rep.report(240.4);
  rep.report(250.1);
  assert.equal(frames.length, 1, 'one frame scheduled for a burst');
  assert.equal(sent.length, 0, 'nothing sent before the frame');
  flush();
  assert.deepEqual(plain(sent), [{ type: 'resize', height: 251 }]);
  rep.report(250.9);
  flush();
  assert.equal(sent.length, 1, 'same integer height is not re-sent');
  rep.report(300);
  rep.report(250.5);
  flush();
  assert.equal(sent.length, 1, 'a burst that ends where it started sends nothing');
  rep.report(528);
  flush();
  assert.deepEqual(plain(sent[1]), { type: 'resize', height: 528 });
  rep.report(NaN);
  flush();
  assert.equal(sent.length, 2, 'non-finite heights are ignored');
});
