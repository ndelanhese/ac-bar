// Onboarding step machine (ui/logic.js, no DOM).
import test from 'node:test';
import assert from 'node:assert/strict';
import vm from 'node:vm';
import fs from 'node:fs';

const window = {};
vm.runInNewContext(fs.readFileSync(new URL('../../ui/logic.js', import.meta.url), 'utf8'), { window, Intl });
const L = window.acbarLogic;
const plain = (x) => JSON.parse(JSON.stringify(x));
const run = (events, s = L.onboardingInit()) => events.reduce(L.onboardingReduce, s);

test('happy path: welcome -> login (enabled) -> network (asked) -> setup', () => {
  let s = L.onboardingInit();
  assert.equal(s.step, 'welcome');
  assert.equal(L.onboardingPrimary(s), 'start');
  assert.deepEqual(plain(L.onboardingProgress(s)), { step: 1, total: 4 });
  s = run([{ type: 'next' }], s);
  assert.equal(s.step, 'login');
  assert.equal(L.onboardingPrimary(s), 'enable');
  s = run([{ type: 'login_result', status: 'enabled', err: null }], s);
  assert.equal(s.step, 'login', 'no auto-advance: the user sees the result');
  assert.equal(L.onboardingPrimary(s), 'continue');
  s = run([{ type: 'next' }], s);
  assert.equal(s.step, 'network');
  assert.equal(L.onboardingPrimary(s), 'allow');
  s = run([{ type: 'probe_start' }], s);
  assert.equal(s.probe, 'busy');
  s = run([{ type: 'probe_result', result: { ok: 'asked' } }], s);
  assert.equal(s.probe, 'asked');
  assert.equal(L.onboardingPrimary(s), 'continue');
  s = run([{ type: 'next' }], s);
  assert.equal(s.step, 'setup');
  assert.deepEqual(plain(L.onboardingProgress(s)), { step: 4, total: 4 });
  s = run([{ type: 'finish', setup: true }], s);
  assert.deepEqual([s.done, s.exit], [true, 'setup']);
});

test('skip from any step finishes to the list', () => {
  for (const n of [0, 1, 2, 3]) {
    const s = run([...Array(n)].map(() => ({ type: 'next' })).concat({ type: 'skip' }));
    assert.deepEqual([s.done, s.exit], [true, 'main'], `after ${n} steps`);
  }
  const later = run([{ type: 'next' }, { type: 'next' }, { type: 'next' }, { type: 'finish', setup: false }]);
  assert.deepEqual([later.done, later.exit], [true, 'main']);
});

test('back walks to the previous step and never before welcome', () => {
  assert.equal(run([{ type: 'back' }]).step, 'welcome');
  assert.equal(run([{ type: 'next' }, { type: 'next' }, { type: 'back' }]).step, 'login');
  assert.equal(run([{ type: 'next' }, { type: 'next' }, { type: 'next' }, { type: 'next' }]).step, 'setup');
});

test('not now on the login step goes on without enabling', () => {
  const s = run([{ type: 'next' }, { type: 'not_now' }]);
  assert.equal(s.step, 'network');
  assert.equal(s.login, null);
  // not_now elsewhere is ignored
  assert.equal(run([{ type: 'not_now' }]).step, 'welcome');
});

test('login requires approval or fails: stays, shows it, offers to go on', () => {
  let s = run([{ type: 'next' }, { type: 'login_result', status: 'requires_approval', err: null }]);
  assert.equal(s.step, 'login');
  assert.equal(L.onboardingPrimary(s), 'continue');
  assert.equal(L.loginNote(s.login, s.loginErr), 'login.status.requires_approval');
  s = run([{ type: 'login_result', status: 'not_registered', err: { code: 'io', detail: 'login_item_not_installed' } }], s);
  assert.equal(L.onboardingPrimary(s), 'enable');
  assert.equal(L.loginNote(s.login, s.loginErr), 'error.detail.login_item_not_installed');
  assert.equal(L.loginNote('enabled', null), 'login.status.enabled');
  assert.equal(L.loginNote('not_registered', null), null);
  // macOS can say not_found before the first registration: no error, so no scary note.
  assert.equal(L.loginNote('not_found', null), null);
});

test('denied probe: one result per click, retry is user driven, never loops', () => {
  let s = run([{ type: 'next' }, { type: 'next' }, { type: 'probe_start' }]);
  // A second click while busy is ignored (no double probe).
  assert.equal(run([{ type: 'probe_start' }], s), s);
  s = run([{ type: 'probe_result', result: { err: { code: 'unreachable', detail: 'no_route' } } }], s);
  assert.equal(s.probe, 'failed');
  assert.deepEqual(plain(s.probeErr), { code: 'unreachable', detail: 'no_route' });
  assert.equal(L.onboardingPrimary(s), 'retry');
  // Going on anyway is allowed.
  assert.equal(run([{ type: 'next' }], s).step, 'setup');
  // A stray late result (no probe running) changes nothing.
  assert.equal(run([{ type: 'probe_result', result: { ok: 'asked' } }], s), s);
  // The probe only ever says the alert was asked for, never that an AC was reached.
  s = run([{ type: 'probe_start' }, { type: 'probe_result', result: { ok: 'reachable' } }], s);
  assert.equal(s.probe, 'asked');
  assert.equal(s.probeErr, null);
});

test('probe result arriving while the popover was hidden is kept for the next show', () => {
  // The Local Network alert takes focus and the popover blur-hides; the state machine has no
  // notion of visibility, so the result lands and the step is unchanged when it reopens.
  let s = run([{ type: 'next' }, { type: 'next' }, { type: 'probe_start' }]);
  s = run([{ type: 'shown' }, { type: 'probe_result', result: { ok: 'asked' } }, { type: 'shown' }], s);
  assert.deepEqual([s.step, s.probe], ['network', 'asked']);
});

test('restart resets everything (Run welcome again)', () => {
  const s = run([{ type: 'next' }, { type: 'skip' }]);
  const r = L.onboardingInit();
  assert.notDeepEqual(s, r);
  assert.deepEqual(plain(r), { step: 'welcome', login: null, loginErr: null, probe: 'idle', probeErr: null, done: false, exit: null });
});

test('done state ignores further events', () => {
  const s = run([{ type: 'skip' }]);
  assert.equal(run([{ type: 'next' }, { type: 'probe_start' }], s), s);
});

test('Start at login switch: enabled on not_found, disabled only for check errors or while busy', () => {
  const sw = (status, err, busy, want) => plain(L.loginSwitch(status, err, busy, want));
  // not_found without an error: macOS may report it before the first registration.
  assert.deepEqual(sw('not_found', null, false), { on: false, disabled: false });
  assert.deepEqual(sw('not_registered', null, false), { on: false, disabled: false });
  assert.deepEqual(sw('enabled', null, false), { on: true, disabled: false });
  assert.deepEqual(sw('requires_approval', null, false), { on: true, disabled: false });
  // The app copy cannot use login items: nothing to toggle.
  assert.deepEqual(sw('not_found', { code: 'io', detail: 'login_item_not_bundled' }, false), { on: false, disabled: true });
  assert.deepEqual(sw('not_found', { code: 'io', detail: 'login_item_not_installed' }, false), { on: false, disabled: true });
  // A failed change can be tried again.
  assert.deepEqual(sw('not_registered', { code: 'io', detail: 'login_item_denied' }, false), { on: false, disabled: false });
  // While a change is in flight, show what the user asked for (optimistic), disabled.
  assert.deepEqual(sw('not_registered', null, true, true), { on: true, disabled: true });
  assert.deepEqual(sw('enabled', null, true, false), { on: false, disabled: true });
  // While the state is being read (no wanted value yet), keep the last known state, disabled.
  assert.deepEqual(sw(null, null, true), { on: false, disabled: true });
});

test('every show re-reads the login item state on Settings and the welcome', () => {
  assert.deepEqual(plain(L.showRequests('setup')), [{ type: 'setup_get' }, { type: 'login_item_get' }]);
  assert.deepEqual(plain(L.showRequests('onboarding')), [{ type: 'login_item_get' }]);
  assert.deepEqual(plain(L.showRequests('main')), []);
});
