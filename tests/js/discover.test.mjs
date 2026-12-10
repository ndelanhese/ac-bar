// Discovery and hub listing on the setup screen: pure logic in ui/logic.js (no DOM).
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

test('a scan runs once at a time and ignores replies it did not ask for', () => {
  let s = L.scanInit();
  assert.equal(s.phase, 'idle');
  assert.equal(L.scanReduce(s, { type: 'result', result: { id: 1, ok: [] } }), s, 'late reply while idle');
  s = L.scanReduce(s, { type: 'start', id: 1 });
  assert.equal(s.phase, 'busy');
  assert.equal(L.scanReduce(s, { type: 'start', id: 2 }), s, 'second start while busy');
  const done = L.scanReduce(s, { type: 'result', result: { id: 1, ok: [{ host: '192.0.2.10' }] } });
  assert.equal(done.phase, 'done');
  assert.equal(done.items.length, 1);
  const none = L.scanReduce(s, { type: 'result', result: { id: 1, ok: [] } });
  assert.equal(none.phase, 'none');
  const failed = L.scanReduce(s, { type: 'result', result: { id: 1, err: { code: 'unreachable', detail: 'no_route' } } });
  assert.equal(failed.phase, 'failed');
  assert.deepEqual(plain(failed.err), { code: 'unreachable', detail: 'no_route' });
  // Starting again from any finished phase is allowed (Search again).
  for (const f of [done, none, failed]) assert.equal(L.scanReduce(f, { type: 'start', id: 2 }).phase, 'busy');
});

test('a reply to an older request is dropped', () => {
  // Scan 1 timed out in the UI; scan 2 is running when scan 1's reply finally arrives.
  let s = L.scanReduce(L.scanInit(), { type: 'start', id: 1 });
  s = L.scanReduce(s, { type: 'timeout' });
  s = L.scanReduce(s, { type: 'start', id: 2 });
  assert.equal(L.scanReduce(s, { type: 'result', result: { id: 1, ok: [{ host: 'old' }] } }), s);
  assert.equal(L.scanReduce(s, { type: 'result', result: { ok: [] } }), s, 'no id: not ours');
  assert.equal(L.scanReduce(s, { type: 'result', result: null }), s);
  assert.equal(L.scanReduce(s, { type: 'result', result: { id: 2, ok: [] } }).phase, 'none');
  // The host still running scan 1 answers scan 2 with scan_busy: shown as a failure.
  const busy = L.scanReduce(s, { type: 'result', result: { id: 2, err: { code: 'io', detail: 'scan_busy' } } });
  assert.equal(busy.phase, 'failed');
  assert.equal(busy.err.detail, 'scan_busy');
});

test('requests carry their id', () => {
  assert.deepEqual(plain(L.discoverRequest(5)), { type: 'discover_midea', id: 5 });
  const form = { region: 'https://openapi.tuyaus.com', tuya: { access_id: ' id ', access_secret: '', hub_ids: 'x' } };
  assert.deepEqual(plain(L.hubsRequest(form, 6)), { type: 'tuya_list_hubs', id: 6, base_url: 'https://openapi.tuyaus.com', access_id: 'id' });
});

test('reopening setup with no unsaved edits forgets old results', () => {
  const done = L.scanReduce(L.scanReduce(L.scanInit(), { type: 'start', id: 1 }), { type: 'result', result: { id: 1, ok: [{}] } });
  assert.equal(L.scanOnReopen(done, false).phase, 'idle');
  assert.equal(L.scanOnReopen(done, true), done, 'unsaved edits keep what led to them');
});

test('a scan with no reply in time fails instead of spinning forever', () => {
  const s = L.scanReduce(L.scanInit(), { type: 'start', id: 1 });
  const t = L.scanReduce(s, { type: 'timeout' });
  assert.equal(t.phase, 'failed');
  assert.equal(t.err.code, 'unreachable');
  assert.equal(L.scanReduce(t, { type: 'result', result: { id: 1, ok: [] } }), t, 'reply after the timeout is dropped');
  assert.equal(L.scanReduce(L.scanInit(), { type: 'timeout' }).phase, 'idle');
});

test('found units are marked when already configured, by id and host', () => {
  const rows = L.discoveredRows([
    { host: '192.0.2.10', device_id: '151732605164864', version: 3 },
    { host: '192.0.2.66', device_id: '151732605164864', version: 3 }, // same id, other host
    { host: '192.0.2.11', device_id: '42', version: 2 },
  ], { host: '192.0.2.10', device_id: '151732605164864' });
  assert.deepEqual(plain(rows.map((r) => [r.host, r.configured])), [['192.0.2.10', true], ['192.0.2.66', false], ['192.0.2.11', false]]);
  assert.deepEqual(plain(L.discoveredRows([{ host: 'h', device_id: '1' }], null).map((r) => r.configured)), [false]);
  // Hostile or broken items are dropped, ids stay strings.
  assert.equal(L.discoveredRows([null, { host: 'h' }, { device_id: '1' }, 'x'], null).length, 0);
});

test('choosing hubs edits the hub id list, at most four', () => {
  assert.equal(L.toggleHubId('', 'ebhub01', true), 'ebhub01');
  assert.equal(L.toggleHubId('ebhub01', 'ebhub02', true), 'ebhub01, ebhub02');
  assert.equal(L.toggleHubId('ebhub01, ebhub02', 'ebhub01', false), 'ebhub02');
  assert.equal(L.toggleHubId('ebhub01', 'ebhub01', true), 'ebhub01', 'no duplicate');
  assert.equal(L.toggleHubId('a, b, c, d', 'e', true), 'a, b, c, d', 'fifth ignored');
});
