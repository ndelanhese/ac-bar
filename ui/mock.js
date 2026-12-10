// Browser-only fake host. A strict no-op inside the app, where wry defines window.ipc.
// Serve the repo root (locales are fetched from ../locales) and open /ui/index.html.
// Query params:
//   lang=pt-BR      locale (default: browser language)
//   pseudo=1        pseudo-locale: every string ~40% longer with accented characters
//   scenario=       loading | setup | unreachable | fail (commands answer with onError) |
//                   empty (no ACs configured: onState([])) | auth (a row with an auth error)
//   view=setup      open the setup screen at load
//   config=fresh    setup: nothing configured, secrets unset (default: configured, secrets set)
//   remotes=        slow | fail | auth | none  (Load remotes reply)
//   save=           fail (token_length) | keychain (no_storage_access) | slow
//   banner=         demo | config | keychain  (setup banner; keychain = secret states unknown)
//   onboarding=1    first run: the welcome screens open at load
//   login=          enabled | requires_approval (after set) | denied (set fails) | unbundled
//                   (default: not registered; set succeeds)
//   probe=          asked (default) | denied (no_route) | timeout | nolan | slow
//   discover=       one | many (default: two, one already set up) | none | denied (no_route) |
//                   nolan | slow | lost (never answers: the UI's own timeout)
//   hubs=           one (default: two, one offline) | none | denied (tuya_service_not_subscribed) |
//                   auth | slow
//   cloud=          Get token and key reply. Default: ok. default_refused | region_other
//                   (device_not_found) | wrong_password | unknown_account | device_not_found |
//                   rate_limited | unavailable | rejected (keys_rejected) |
//                   lan (unit check: connect_timeout) | offline (dns_failed) | busy (scan_busy) |
//                   expired (ok, but Save answers midea_cloud_expired) | slow | lost
//   fill=1          setup: "More options" open with a made-up own account, for screenshots
// window.__mock.sent holds every message the UI posted (for counting debounced commands).
(function () {
  if (window.ipc) return;

  const params = new URLSearchParams(location.search);
  const scenario = params.get('scenario') || '';
  const now = Math.floor(Date.now() / 1000);
  document.documentElement.classList.add('mock');

  const devices = [
    { id: 'living', name: 'Living room', kind: 'midea',
      state: { ok: { power: true, temp_c: 23, mode: 'cool', fan: 'auto', source: 'live' } } },
    { id: 'bedroom', name: 'Bedroom', kind: 'tuya_ir',
      state: { ok: { power: true, temp_c: 22, mode: 'dry', fan: 'low', source: { last_sent: { at_unix: now - 180 } } } } },
    { id: 'office', name: 'Office', kind: 'tuya_ir',
      state: { ok: { power: false, temp_c: 24, mode: 'cool', fan: 'auto', source: { last_sent: { at_unix: 0 } } } } },
  ];
  if (scenario === 'setup') devices[2].state = { err: { code: 'setup_needed', detail: 'no_driver' } };
  if (scenario === 'unreachable') devices[0].state = { err: { code: 'unreachable', detail: 'timeout' } };
  if (scenario === 'auth') devices[1].state = { err: { code: 'auth', detail: '1010' } };
  if (scenario === 'empty') devices.length = 0;

  const fresh = params.get('config') === 'fresh';
  const REGIONS = [
    ['us_west', 'https://openapi.tuyaus.com'], ['us_east', 'https://openapi-ueaz.tuyaus.com'],
    ['eu_central', 'https://openapi.tuyaeu.com'], ['eu_west', 'https://openapi-weaz.tuyaeu.com'],
    ['china', 'https://openapi.tuyacn.com'], ['india', 'https://openapi.tuyain.com'],
    ['singapore', 'https://openapi-sg.iotbing.com'],
  ].map(function (r) { return { id: r[0], url: r[1] }; });
  const setupView = {
    config: fresh
      ? { tuya_base_url: 'https://openapi.tuyaus.com', midea: null, tuya: [] }
      : {
          tuya_base_url: 'https://openapi.tuyaus.com',
          midea: { name: 'Living room', host: '192.168.1.50', device_id: '151732605164864' },
          tuya: [
            { name: 'Bedroom', hub_id: 'eb1a2b3c4d5e6f7a8b9c', remote_id: 'rm-philco' },
            { name: 'Office', hub_id: 'eb1a2b3c4d5e6f7a8b9c', remote_id: 'rm-samsung' },
          ],
        },
    // Keychain denied: the host could not read the items, so their state is unknown.
    secrets: (function (state) {
      return { midea_token: state, midea_key: state, tuya_access_id: state, tuya_secret: state };
    })(params.get('banner') === 'keychain' ? 'unknown' : fresh ? 'unset' : 'set'),
    regions: REGIONS,
    config_error: params.get('banner') === 'config' ? 'config_parse' : null,
    keychain_error: params.get('banner') === 'keychain' ? { code: 'setup_needed', detail: 'no_storage_access' } : null,
    demo: params.get('banner') === 'demo',
  };
  const remotesMode = params.get('remotes') || '';
  const loginMode = params.get('login') || '';
  const probeMode = params.get('probe') || 'asked';
  // requires_approval: what macOS answers once the app is registered but not yet allowed.
  let loginStatus = loginMode === 'enabled' ? 'enabled' : loginMode === 'unbundled' ? 'not_found' : 'not_registered';
  function loginReply(err) {
    if (loginMode === 'unbundled') return { status: 'not_found', err: { code: 'io', detail: 'login_item_not_bundled' } };
    return { status: loginStatus, err: err || null };
  }
  const saveMode = params.get('save') || '';
  const discoverMode = params.get('discover') || '';
  const hubsMode = params.get('hubs') || '';
  const cloudMode = params.get('cloud') || '';
  // The README example subnet (192.168.1.x) and made-up ids only.
  const UNITS = [
    { host: '192.168.1.50', port: 6444, device_id: '151732605164864', device_type: 172, version: 3 },
    { host: '192.168.1.51', port: 6444, device_id: '20015998343868', device_type: 172, version: 3 },
    { host: '192.168.1.52', port: 6444, device_id: '66', device_type: 172, version: 2 },
  ];
  const HUBS = [
    { id: 'eb1a2b3c4d5e6f7a8b9c', name: 'Living room IR', online: true },
    { id: 'eb9f8e7d6c5b4a3f2e1d', name: 'Bedroom IR', online: false },
  ];

  const ACCENTS = { a: 'á', e: 'é', i: 'î', o: 'ö', u: 'ü', c: 'ç', n: 'ñ', s: 'š', A: 'Å', E: 'É', O: 'Ø' };
  // Accents every vowel-ish letter and pads by ~40% (placeholders like {time} are kept intact).
  function pseudo(dict) {
    const out = {};
    Object.keys(dict).forEach(function (k) {
      const v = dict[k];
      const accented = v.replace(/\{[^}]*\}|[aeioucnsAEO]/g, function (m) { return ACCENTS[m] || m; });
      const pad = Math.max(2, Math.round(v.length * 0.4));
      out[k] = '[' + accented + ' ' + '~'.repeat(pad) + ']';
    });
    return out;
  }

  function clone(x) {
    return JSON.parse(JSON.stringify(x));
  }

  let initialized = false;
  let markReady;
  const ready = new Promise(function (r) { markReady = r; });
  async function init() {
    const want = params.get('lang') || (navigator.language.toLowerCase().startsWith('pt') ? 'pt-BR' : 'en');
    const load = function (tag) {
      return fetch('../locales/' + tag + '.json').then(function (r) { return r.json(); });
    };
    const en = await load('en');
    let dict = want === 'en' ? en : await load(want);
    if (params.get('pseudo') === '1') dict = pseudo(dict);
    window.acbar.onInit({ locale: want, dict: dict, fallbackDict: en });
    markReady();
  }

  function reply(fn, ms) {
    setTimeout(fn, ms);
  }

  function handle(msg) {
    if (msg.type === 'get_state') {
      const first = !initialized;
      initialized = true;
      (first ? init() : Promise.resolve()).then(function () {
        if (scenario === 'loading') return; // stay on the skeleton
        reply(function () { window.acbar.onState(clone(devices)); }, first ? 500 : 250);
      });
    } else if (msg.type === 'setup_get') {
      reply(function () { window.acbar.onSetup(clone(setupView)); }, 120);
    } else if (msg.type === 'setup_load_remotes') {
      reply(function () {
        if (remotesMode === 'fail') return window.acbar.onRemotes({ err: { code: 'unreachable', detail: 'timeout' } });
        if (remotesMode === 'auth') return window.acbar.onRemotes({ err: { code: 'auth', detail: '1004' } });
        if (remotesMode === 'none') return window.acbar.onRemotes({ ok: [] });
        const hubs = msg.hub_ids;
        const list = [
          { hub_id: hubs[0], id: 'rm-philco', name: 'Philco AC' },
          { hub_id: hubs[0], id: 'rm-samsung', name: 'Samsung AC' },
          { hub_id: hubs[hubs.length - 1], id: 'rm-tv', name: 'Living room TV' },
        ];
        window.acbar.onRemotes({ ok: list });
      }, remotesMode === 'slow' ? 60000 : 900);
    } else if (msg.type === 'setup_save') {
      reply(function () {
        if (saveMode === 'fail') return window.acbar.onSetupResult({ err: { code: 'invalid', detail: 'token_length' } });
        if (saveMode === 'keychain') return window.acbar.onSetupResult({ err: { code: 'setup_needed', detail: 'no_storage_access' } });
        if (msg.midea_cloud_keys && cloudMode === 'expired') return window.acbar.onSetupResult({ err: { code: 'invalid', detail: 'midea_cloud_expired' } });
        if (msg.midea_cloud_keys) { setupView.secrets.midea_token = 'set'; setupView.secrets.midea_key = 'set'; }
        if (msg.midea) setupView.config.midea = msg.midea;
        setupView.config.tuya = msg.tuya;
        Object.keys(msg.secrets).forEach(function (k) { setupView.secrets[k] = 'set'; });
        window.acbar.onSetupResult({ ok: true });
      }, saveMode === 'slow' ? 60000 : 700);
    } else if (msg.type === 'onboarding_get') {
      const first = params.get('onboarding') === '1';
      // After onInit (the locale must be loaded before the welcome text renders).
      ready.then(function () { reply(function () { window.acbar.onOnboarding({ done: !first }); }, 50); });
    } else if (msg.type === 'login_item_get') {
      reply(function () { window.acbar.onLoginItem(loginReply()); }, 80);
    } else if (msg.type === 'login_item_set') {
      reply(function () {
        if (loginMode === 'denied') return window.acbar.onLoginItem(loginReply({ code: 'io', detail: 'login_item_denied' }));
        const on = loginMode === 'requires_approval' ? 'requires_approval' : 'enabled';
        loginStatus = msg.enabled ? on : 'not_registered';
        window.acbar.onLoginItem(loginReply());
      }, 450);
    } else if (msg.type === 'local_network_probe') {
      reply(function () {
        const r = {
          asked: { ok: 'asked' },
          denied: { err: { code: 'unreachable', detail: 'no_route' } },
          timeout: { err: { code: 'unreachable', detail: 'connect_timeout' } },
          nolan: { err: { code: 'unreachable', detail: 'no_local_network' } },
        }[probeMode];
        if (r) window.acbar.onProbe(r);
      }, probeMode === 'slow' ? 60000 : 900);
    } else if (msg.type === 'discover_midea') {
      if (discoverMode === 'lost') return;
      reply(function () {
        const r = {
          one: { ok: UNITS.slice(1, 2) },
          many: { ok: UNITS },
          none: { ok: [] },
          denied: { err: { code: 'unreachable', detail: 'no_route' } },
          nolan: { err: { code: 'unreachable', detail: 'no_local_network' } },
        }[discoverMode] || { ok: UNITS.slice(0, 2) };
        window.acbar.onDiscovered(clone(Object.assign({ id: msg.id }, r)));
      }, discoverMode === 'slow' ? 60000 : 1800);
    } else if (msg.type === 'tuya_list_hubs') {
      reply(function () {
        const r = {
          one: { ok: HUBS.slice(0, 1) },
          none: { ok: [] },
          denied: { err: { code: 'remote', detail: 'tuya_service_not_subscribed' } },
          auth: { err: { code: 'auth', detail: '1004' } },
        }[hubsMode] || { ok: HUBS };
        window.acbar.onHubs(clone(Object.assign({ id: msg.id }, r)));
      }, hubsMode === 'slow' ? 60000 : 900);
    } else if (msg.type === 'midea_cloud_fetch') {
      // Like the host: the reply says ok or why not, never the keys.
      if (cloudMode === 'lost') return;
      reply(function () {
        const r = {
          default_refused: { err: { code: 'remote', detail: 'midea_cloud_default_refused' } },
          region_other: { err: { code: 'remote', detail: 'midea_cloud_device_not_found' } },
          wrong_password: { err: { code: 'auth', detail: 'midea_cloud_wrong_password' } },
          unknown_account: { err: { code: 'auth', detail: 'midea_cloud_unknown_account' } },
          device_not_found: { err: { code: 'remote', detail: 'midea_cloud_device_not_found' } },
          rate_limited: { err: { code: 'remote', detail: 'midea_cloud_rate_limited' } },
          unavailable: { err: { code: 'remote', detail: 'midea_cloud_unavailable' } },
          rejected: { err: { code: 'auth', detail: 'midea_cloud_keys_rejected' } },
          lan: { err: { code: 'unreachable', detail: 'connect_timeout' }, lan: true },
          offline: { err: { code: 'unreachable', detail: 'dns_failed' } },
          busy: { err: { code: 'io', detail: 'scan_busy' } },
        }[cloudMode] || { ok: true };
        window.acbar.onMideaCloud(Object.assign({ id: msg.id, lan: false }, r));
      }, cloudMode === 'slow' ? 60000 : 1400);
    } else if (msg.type === 'hide') {
      window.acbar.onHide();
    } else if (msg.type === 'command') {
      const d = devices.find(function (x) { return x.id === msg.ac; });
      reply(function () {
        // Like the host: a failed command gets onError only (no onState after it).
        if (scenario === 'fail' || !d || !d.state.ok) {
          window.acbar.onError(msg.ac, { code: scenario === 'fail' ? 'remote' : 'unreachable' });
          return;
        }
        const s = window.acbarLogic.applyCommand(d.state.ok, msg.cmd);
        if (s.source !== 'live') s.source = { last_sent: { at_unix: Math.floor(Date.now() / 1000) } };
        d.state = { ok: s };
        window.acbar.onState(clone(devices));
      }, 300);
    }
  }

  window.__mock = { sent: [], devices: devices };
  if (params.get('view') === 'setup') {
    window.addEventListener('load', function () {
      setTimeout(function () {
        document.getElementById('settings').click();
        if (params.get('fill') === '1') {
          document.getElementById('cloud-more').open = true;
          document.getElementById('f-cloud-account').value = 'someone@example.com';
        }
      }, 700);
    });
  }
  window.ipc = {
    postMessage: function (raw) {
      const msg = JSON.parse(raw);
      window.__mock.sent.push(msg);
      handle(msg);
    },
  };
})();
