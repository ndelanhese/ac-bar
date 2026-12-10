// Browser-only fake host. A strict no-op inside the app, where wry defines window.ipc.
// Serve the repo root (locales are fetched from ../locales) and open /ui/index.html.
// Query params:
//   lang=pt-BR      locale (default: browser language)
//   pseudo=1        pseudo-locale: every string ~40% longer with accented characters
//   scenario=       loading | setup | unreachable | fail (commands answer with onError)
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
  async function init() {
    const want = params.get('lang') || (navigator.language.toLowerCase().startsWith('pt') ? 'pt-BR' : 'en');
    const load = function (tag) {
      return fetch('../locales/' + tag + '.json').then(function (r) { return r.json(); });
    };
    const en = await load('en');
    let dict = want === 'en' ? en : await load(want);
    if (params.get('pseudo') === '1') dict = pseudo(dict);
    window.acbar.onInit({ locale: want, dict: dict, fallbackDict: en });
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
    } else if (msg.type === 'command') {
      const d = devices.find(function (x) { return x.id === msg.ac; });
      reply(function () {
        if (scenario === 'fail' || !d || !d.state.ok) {
          window.acbar.onError(msg.ac, { code: scenario === 'fail' ? 'remote' : 'unreachable' });
          window.acbar.onState(clone(devices));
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
  window.ipc = {
    postMessage: function (raw) {
      const msg = JSON.parse(raw);
      window.__mock.sent.push(msg);
      handle(msg);
    },
  };
})();
