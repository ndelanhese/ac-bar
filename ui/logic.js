// Pure UI logic (no DOM), exposed as window.acbarLogic. Unit tested under Node.
(function () {
  const MIN_TEMP = 16;
  const MAX_TEMP = 30;
  const FANS = ['auto', 'low', 'mid', 'high'];

  function clampTemp(n) {
    return Math.min(MAX_TEMP, Math.max(MIN_TEMP, Math.round(n)));
  }

  function commandMessage(ac, cmd) {
    return { type: 'command', ac: ac, cmd: cmd };
  }

  // Trailing debounce per AC: only the last value pushed inside `delay` ms is sent.
  // pending() mirrors the Rust Service overlay: values not yet sent override host state.
  function createTempDebouncer(send, opts) {
    const o = opts || {};
    const delay = o.delay || 400;
    const setTimer = o.setTimer || setTimeout;
    const clearTimer = o.clearTimer || clearTimeout;
    const timers = {};
    const values = {};
    return {
      push: function (ac, value) {
        values[ac] = value;
        if (timers[ac] !== undefined) clearTimer(timers[ac]);
        timers[ac] = setTimer(function () {
          const v = values[ac];
          delete timers[ac];
          delete values[ac];
          send(ac, v);
        }, delay);
      },
      pending: function () {
        return Object.assign({}, values);
      },
      // Send everything still waiting now (popover hiding: a hidden WebView's timers are
      // not to be trusted with a command the user already made).
      flush: function () {
        Object.keys(values).forEach(function (ac) {
          clearTimer(timers[ac]);
          const v = values[ac];
          delete timers[ac];
          delete values[ac];
          send(ac, v);
        });
      },
    };
  }

  // Coalesces content-height changes to one {type:"resize"} per animation frame, in whole
  // CSS pixels (rounded up so nothing is clipped), and skips heights already sent.
  function createHeightReporter(post, opts) {
    const raf = (opts && opts.raf) || requestAnimationFrame;
    let latest = null;
    let sent = null;
    let scheduled = false;
    return {
      report: function (h) {
        if (!Number.isFinite(h)) return;
        latest = Math.ceil(h);
        if (scheduled) return;
        scheduled = true;
        raf(function () {
          scheduled = false;
          if (latest === sent) return;
          sent = latest;
          post({ type: 'resize', height: sent });
        });
      },
    };
  }

  function overlayViews(views, pending) {
    return views.map(function (v) {
      const t = pending[v.id];
      if (t === undefined || !v.state || !v.state.ok) return v;
      return Object.assign({}, v, { state: { ok: Object.assign({}, v.state.ok, { temp_c: t }) } });
    });
  }

  function applyCommand(state, cmd) {
    const s = Object.assign({}, state);
    if ('set_power' in cmd) s.power = cmd.set_power;
    if ('set_temp' in cmd) s.temp_c = clampTemp(cmd.set_temp);
    if ('set_mode' in cmd) s.mode = cmd.set_mode;
    if ('set_fan' in cmd) s.fan = cmd.set_fan;
    return s;
  }

  // Unix seconds of the last IR command, or null when live / nothing sent yet (at_unix 0).
  function sentAt(state) {
    const ls = state && state.source && state.source.last_sent;
    return ls && ls.at_unix > 0 ? ls.at_unix : null;
  }

  function rowVariant(view) {
    if (view.state.ok) return 'ok';
    const code = view.state.err && view.state.err.code;
    if (code === 'setup_needed') return 'setup';
    if (code === 'unreachable') return 'unreachable';
    return 'error';
  }

  const ERROR_CODES = ['unreachable', 'auth', 'remote', 'setup_needed', 'io', 'invalid'];
  function errorKey(err) {
    return err && ERROR_CODES.indexOf(err.code) >= 0 ? 'error.' + err.code : 'error.unknown';
  }

  // Network failure tokens (Rust `net::HINT_TOKENS`): shown as a VPN-aware hint under the error.
  // Checked against Rust by tests/i18n.rs (ui_hint_token_lists_match_rust).
  const HINT_TOKENS = ['no_route', 'connect_timeout', 'connection_refused', 'tls_untrusted', 'proxy_blocked', 'dns_failed', 'clock_skew'];
  // Tokens both drivers emit (Rust `net::PER_KIND_HINT_TOKENS`): LAN or cloud copy by AC kind.
  const PER_KIND_HINT_TOKENS = ['no_route', 'connect_timeout', 'connection_refused'];
  const HINT_SIDE = { midea: 'lan', tuya_ir: 'cloud' };
  function hintKey(err, kind) {
    const t = err && err.detail;
    if (HINT_TOKENS.indexOf(t) < 0) return null;
    const side = PER_KIND_HINT_TOKENS.indexOf(t) >= 0 && HINT_SIDE[kind];
    return side ? 'error.hint.' + side + '.' + t : 'error.hint.' + t;
  }
  // What screen readers hear: the error, then its hint when there is one.
  function errorAnnouncement(err, kind, t) {
    const hint = hintKey(err, kind);
    return hint ? t(errorKey(err)) + ' ' + t(hint) : t(errorKey(err));
  }

  // Credentials rejected or setup missing: the fix is in Settings, not in retrying.
  function errorAction(err) {
    const code = err && err.code;
    return code === 'auth' || code === 'setup_needed' ? 'settings' : 'retry';
  }

  // errors: acId -> { err, seq } where seq is the get_state counter when the error arrived.
  // A healthy row from a get_state sent after the error (seq > err.seq) resolves it.
  function clearResolvedErrors(errors, views, stateSeq) {
    const out = {};
    Object.keys(errors).forEach(function (id) {
      const v = views.find(function (x) { return x.id === id; });
      const healed = v && v.state && v.state.ok && stateSeq > errors[id].seq;
      if (!healed) out[id] = errors[id];
    });
    return out;
  }

  function listState(views) {
    if (!views) return 'loading';
    return views.length ? 'list' : 'empty';
  }

  // "<key>_one" or "<key>_other" by the locale's plural rules (other categories fall back).
  function pluralKey(prefix, locale, n) {
    let cat = 'other';
    try { cat = new Intl.PluralRules(locale).select(n); } catch (e) { /* bad tag: other */ }
    return prefix + (cat === 'one' ? '_one' : '_other');
  }

  function formatCount(locale, n) {
    try { return new Intl.NumberFormat(locale).format(n); } catch (e) { return String(n); }
  }

  function summaryText(t, locale, on, total) {
    if (!total) return '';
    // 0 has its own key (pt-BR plural rules put 0 in "one"); same rule as Rust i18n::count_key.
    const key = on === 0 ? 'app.summary_zero' : pluralKey('app.summary', locale, on);
    return t(key, { count: formatCount(locale, on), total: formatCount(locale, total) });
  }

  // ---------- Setup screen (mirrors src/setup.rs; Rust re-validates everything) ----------

  const ID_RE = /^[A-Za-z0-9_-]{1,64}$/;
  const IPV4_RE = /^(25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)(\.(25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)){3}$/;
  const MAX_NAME = 64;

  function parseHubIds(text) {
    const out = [];
    String(text || '').split(/[\s,]+/).forEach(function (h) {
      if (h && out.indexOf(h) < 0) out.push(h);
    });
    return out;
  }

  function hexIssue(value, bytes, field) {
    if (!/^[0-9a-fA-F]*$/.test(value)) return field + '_not_hex';
    return value.length === bytes * 2 ? null : field + '_length';
  }

  function credIssue(value, field) {
    return /\s/.test(value) || value.length > 256 ? field + '_invalid' : null;
  }

  // Returns an error token (same as Rust's `error.detail.<token>`) or null.
  // ctx.secrets: { midea_token: 'set' | 'unset' | 'unknown', ... }. A blank secret is an
  // error only when the host read the Keychain and it is really not there ('unset'); for
  // 'set' or 'unknown' (Keychain denied / not read yet, or no status) blank means "keep what
  // is stored" and the host decides on Save. ctx.cloud: token and key fetched from the Midea
  // cloud wait in the host, so a blank Midea token/key is fine too.
  function validateField(field, raw, ctx) {
    const v = String(raw == null ? '' : raw).trim();
    const states = (ctx && ctx.secrets) || {};
    const secret = function (key, field, check) {
      if (!v && ctx && ctx.cloud && (key === 'midea_token' || key === 'midea_key')) return null;
      if (!v) return states[key] === 'unset' ? field + '_missing' : null;
      return check();
    };
    if (field === 'midea.name' || field.indexOf('remote:') === 0) {
      if (!v) return 'name_missing';
      return Array.from(v).length > MAX_NAME || /[\u0000-\u001f\u007f]/.test(v) ? 'name_too_long' : null;
    }
    switch (field) {
      case 'midea.host':
        return IPV4_RE.test(v) || (/^[0-9a-fA-F:.]+$/.test(v) && v.indexOf(':') >= 0) ? null : 'host_invalid';
      case 'midea.device_id':
        return /^\d{1,20}$/.test(v) && /[1-9]/.test(v) ? null : 'device_id_invalid';
      case 'midea.token':
        return secret('midea_token', 'token', function () { return hexIssue(v, 64, 'token'); });
      case 'midea.key':
        return secret('midea_key', 'key', function () { return hexIssue(v, 32, 'key'); });
      case 'tuya.access_id':
        return secret('tuya_access_id', 'access_id', function () { return credIssue(v, 'access_id'); });
      case 'tuya.access_secret':
        return secret('tuya_secret', 'access_secret', function () { return credIssue(v, 'access_secret'); });
      case 'tuya.hub_ids': {
        const hubs = parseHubIds(v);
        const ok = hubs.length > 0 && hubs.length <= 4 && hubs.every(function (h) { return ID_RE.test(h); });
        return ok ? null : 'hub_id_invalid';
      }
    }
    return null;
  }

  const MIDEA_FIELDS = ['name', 'host', 'device_id', 'token', 'key'];

  function mideaFilled(form) {
    return MIDEA_FIELDS.some(function (f) { return String(form.midea[f] || '').trim() !== ''; });
  }

  function selectedRemotes(form) {
    return form.remotes.filter(function (r) { return r.selected; });
  }

  // { field: token } for every invalid field. Sections left empty are not validated.
  function validateForm(form, secretStates) {
    const ctx = { secrets: secretStates || {}, cloud: !!form.midea.cloud };
    const errs = {};
    const check = function (field, value) {
      const e = validateField(field, value, ctx);
      if (e) errs[field] = e;
    };
    if (mideaFilled(form)) {
      MIDEA_FIELDS.forEach(function (f) { check('midea.' + f, form.midea[f]); });
    }
    const picked = selectedRemotes(form);
    if (picked.length) {
      check('tuya.access_id', form.tuya.access_id);
      check('tuya.access_secret', form.tuya.access_secret);
      picked.forEach(function (r) { check('remote:' + r.id, r.name); });
    }
    return errs;
  }

  function buildSaveRequest(form) {
    const trim = function (x) { return String(x || '').trim(); };
    const secrets = {};
    const put = function (k, v) { if (trim(v)) secrets[k] = trim(v); };
    const req = { type: 'setup_save', tuya_base_url: form.region, tuya: [], secrets: secrets };
    if (mideaFilled(form)) {
      req.midea = { name: trim(form.midea.name), host: trim(form.midea.host), device_id: trim(form.midea.device_id) };
      put('midea_token', form.midea.token);
      put('midea_key', form.midea.key);
      // Keys from "Get token and key" stay in the host; typed values win over them.
      if (form.midea.cloud && !trim(form.midea.token) && !trim(form.midea.key)) req.midea_cloud_keys = true;
    }
    const picked = selectedRemotes(form);
    req.tuya = picked.map(function (r) { return { name: trim(r.name), hub_id: r.hub_id, remote_id: r.id }; });
    if (picked.length) {
      put('tuya_access_id', form.tuya.access_id);
      put('tuya_secret', form.tuya.access_secret);
    }
    return req;
  }

  const DETAIL_FIELDS = {
    host_invalid: 'midea.host',
    device_id_invalid: 'midea.device_id',
    token_missing: 'midea.token', token_not_hex: 'midea.token', token_length: 'midea.token',
    key_missing: 'midea.key', key_not_hex: 'midea.key', key_length: 'midea.key',
    access_id_missing: 'tuya.access_id', access_id_invalid: 'tuya.access_id',
    access_secret_missing: 'tuya.access_secret', access_secret_invalid: 'tuya.access_secret',
    hub_id_invalid: 'tuya.hub_ids',
    region_invalid: 'tuya.region',
    midea_cloud_account_missing: 'midea.cloud_account', midea_cloud_unknown_account: 'midea.cloud_account',
    midea_cloud_password_missing: 'midea.cloud_password', midea_cloud_wrong_password: 'midea.cloud_password',
    midea_cloud_password_unsupported: 'midea.cloud_password', midea_cloud_password_too_long: 'midea.cloud_password',
  };

  function fieldForDetail(token) {
    return Object.prototype.hasOwnProperty.call(DETAIL_FIELDS, token) ? DETAIL_FIELDS[token] : null;
  }

  function remotesFromConfig(cfg) {
    return ((cfg && cfg.tuya) || []).map(function (a) {
      return { hub_id: a.hub_id, id: a.remote_id, label: a.remote_id, selected: true, name: a.name };
    });
  }

  // Loaded remotes (in hub order) keep the user's selection and room names; configured
  // remotes the hub no longer lists stay at the end so a save never drops them silently.
  function mergeRemotes(current, loaded) {
    const byId = {};
    current.forEach(function (r) { byId[r.id] = r; });
    const out = loaded.map(function (r) {
      const old = byId[r.id];
      const label = r.name || r.id;
      return old
        ? { hub_id: r.hub_id, id: r.id, label: label, selected: old.selected, name: old.name }
        : { hub_id: r.hub_id, id: r.id, label: label, selected: false, name: label };
    });
    current.forEach(function (r) {
      const listed = loaded.some(function (x) { return x.id === r.id; });
      if (!listed && r.selected) out.push(r);
    });
    return out;
  }

  // ---------- Find (Midea discovery, Tuya hubs) ----------

  // One scan at a time: idle -> busy -> done | none | failed. Replies that arrive while not busy
  // (after a timeout, or never asked for) are dropped. The host bounds a scan at a few seconds;
  // the UI's own timeout only guards against a reply that never comes.
  // `req`: id of the request in flight; a reply is taken only when it echoes that id.
  function scanInit() {
    return { phase: 'idle', items: [], err: null, req: null };
  }

  function scanReduce(s, ev) {
    switch (ev.type) {
      case 'start':
        return s.phase === 'busy' ? s : { phase: 'busy', items: [], err: null, req: ev.id };
      case 'result': {
        const r = ev.result || {};
        if (s.phase !== 'busy' || r.id !== s.req) return s;
        if (r.ok) {
          const items = Array.isArray(r.ok) ? r.ok : [];
          return { phase: items.length ? 'done' : 'none', items: items, err: null, req: null };
        }
        return { phase: 'failed', items: [], err: r.err || {}, req: null };
      }
      case 'timeout':
        return s.phase === 'busy' ? { phase: 'failed', items: [], err: { code: 'unreachable' }, req: null } : s;
      default:
        return s;
    }
  }

  // Setup opened again with no unsaved edits: old results would describe a stale network.
  function scanOnReopen(s, dirty) {
    return dirty ? s : scanInit();
  }

  // Found Midea units for display; `configured`: the unit already in config.toml (same id and
  // host, so a spoofed reply reusing the id is not marked).
  function discoveredRows(found, configured) {
    const id = configured && configured.device_id ? String(configured.device_id) : null;
    const host = configured && configured.host ? String(configured.host) : null;
    return (Array.isArray(found) ? found : [])
      .filter(function (d) { return d && typeof d.host === 'string' && typeof d.device_id === 'string'; })
      .map(function (d) {
        return { host: d.host, device_id: d.device_id, version: d.version, configured: d.device_id === id && d.host === host };
      });
  }

  // Adds or removes a hub id in the comma-separated hub field (at most 4, like the host).
  function toggleHubId(text, id, on) {
    const hubs = parseHubIds(text).filter(function (h) { return h !== id; });
    if (on) {
      const before = parseHubIds(text);
      if (before.indexOf(id) >= 0) return before.join(', ');
      if (hubs.length < 4) hubs.push(id);
    }
    return hubs.join(', ');
  }

  function discoverRequest(id) {
    return { type: 'discover_midea', id: id };
  }

  function hubsRequest(form, req) {
    const msg = { type: 'tuya_list_hubs', id: req, base_url: form.region };
    const id = String(form.tuya.access_id || '').trim();
    const secret = String(form.tuya.access_secret || '').trim();
    if (id) msg.access_id = id;
    if (secret) msg.access_secret = secret;
    return msg;
  }

  // ---------- Get token and key (Midea cloud) ----------

  // idle -> busy -> ready | failed. The keys never reach the UI: `ready` only means the host
  // holds them for Save. Same request-id discipline as the scans; `reset` forgets them (unit
  // changed, saved, setup reopened, token typed by hand) and drops a reply still on its way.
  // `own`: the request used the user's own account (else msmart-ng's public default one).
  // `until`: after a wrong password or a sign-in pause on the user's own account, no new
  // own-account try before this time (ms), so the user cannot hammer it into a lockout.
  const CLOUD_COOLDOWN_MS = 30000;
  const COOLDOWN_DETAILS = ['midea_cloud_wrong_password', 'midea_cloud_rate_limited'];

  function cloudInit() {
    return { phase: 'idle', req: null, err: null, lan: false, own: false, until: 0 };
  }

  // Whole seconds left before the own account may be tried again (0 = now).
  function cloudCooldown(s, now) {
    const left = ((s && s.until) || 0) - now;
    return left > 0 ? Math.ceil(left / 1000) : 0;
  }

  function cloudReduce(s, ev) {
    switch (ev.type) {
      case 'start':
        if (s.phase === 'busy') return s;
        if (ev.own === true && cloudCooldown(s, ev.now || 0) > 0) return s;
        return { phase: 'busy', req: ev.id, err: null, lan: false, own: ev.own === true, until: s.until || 0 };
      case 'result': {
        const r = ev.result || {};
        if (s.phase !== 'busy' || r.id !== s.req) return s;
        if (r.ok === true) return { phase: 'ready', req: null, err: null, lan: false, own: s.own, until: 0 };
        const err = r.err || {};
        const cool = s.own && COOLDOWN_DETAILS.indexOf(err.detail) >= 0;
        return { phase: 'failed', req: null, err: err, lan: r.lan === true, own: s.own, until: cool ? (ev.now || 0) + CLOUD_COOLDOWN_MS : s.until || 0 };
      }
      case 'timeout':
        return s.phase === 'busy' ? { phase: 'failed', req: null, err: { code: 'unreachable' }, lan: false, own: s.own, until: s.until || 0 } : s;
      case 'reset': {
        // The cooldown outlives a reset (picking another unit must not skip it).
        if (s.phase === 'idle') return s;
        const fresh = cloudInit();
        fresh.until = s.until || 0;
        return fresh;
      }
      default:
        return s;
    }
  }

  function cloudReady(s) {
    return s.phase === 'ready';
  }

  // Whether the optional own-account fields are in use (either one typed).
  function cloudOwn(account, password) {
    return !!(String(account || '').trim() || String(password || ''));
  }

  // The `midea_cloud_fetch` message. No account: just the unit and the region of msmart-ng's
  // public default account. Own account: email (trimmed) and password (as typed), once.
  function cloudRequest(form, opts, id) {
    const o = opts || {};
    const msg = {
      type: 'midea_cloud_fetch', id: id,
      host: String(form.midea.host || '').trim(), device_id: String(form.midea.device_id || '').trim(),
      region: String(o.region || 'DE'),
    };
    if (cloudOwn(o.account, o.password)) {
      msg.account = String(o.account || '').trim();
      msg.password = String(o.password || '');
    }
    return msg;
  }

  // { unit: 'need_unit' } when the AC is not known yet, else { field: token } per missing input.
  // Both own-account fields blank is fine (no account needed); one alone is not.
  function cloudCheck(form, account, password) {
    const ctx = { secrets: {} };
    if (validateField('midea.host', form.midea.host, ctx) || validateField('midea.device_id', form.midea.device_id, ctx)) {
      return { unit: 'need_unit' };
    }
    const errs = {};
    if (!cloudOwn(account, password)) return errs;
    if (!String(account || '').trim()) errs['midea.cloud_account'] = 'midea_cloud_account_missing';
    if (!String(password || '')) errs['midea.cloud_password'] = 'midea_cloud_password_missing';
    return errs;
  }

  // Locale keys to try in order (first one the dictionary has wins) and the hint, if any.
  // `lan`: it failed while checking the keys with the AC, so LAN copy and LAN hints apply.
  // `own`: the user's account was used; else no-account copy comes first where it differs.
  function cloudMessage(err, lan, own) {
    const e = err || {};
    const detail = 'error.detail.' + e.detail;
    if (lan) return { keys: [detail, 'setup.cloud.error.lan'], hint: hintKey(e, 'midea') };
    const keys = [detail, 'setup.cloud.error.' + e.code, 'setup.cloud.error.generic'];
    if (!own) keys.unshift('setup.cloud.default.' + e.detail);
    return { keys: keys, hint: hintKey(e, 'tuya_ir') };
  }

  // ---------- Onboarding (welcome -> start at login -> local network -> setup hand-off) ----------

  const ONBOARDING_STEPS = ['welcome', 'login', 'network', 'setup'];

  function onboardingInit() {
    return { step: 'welcome', login: null, loginErr: null, probe: 'idle', probeErr: null, done: false, exit: null };
  }

  // Pure reducer; unknown events and anything after `done` return the same object.
  function onboardingReduce(s, ev) {
    if (s.done) return s;
    const i = ONBOARDING_STEPS.indexOf(s.step);
    const to = function (patch) { return Object.assign({}, s, patch); };
    switch (ev.type) {
      case 'next':
        return i < ONBOARDING_STEPS.length - 1 ? to({ step: ONBOARDING_STEPS[i + 1] }) : s;
      case 'back':
        return i > 0 ? to({ step: ONBOARDING_STEPS[i - 1] }) : s;
      case 'not_now':
        return s.step === 'login' ? to({ step: 'network' }) : s;
      case 'skip':
        return to({ done: true, exit: 'main' });
      case 'finish':
        return to({ done: true, exit: ev.setup ? 'setup' : 'main' });
      case 'login_result':
        return to({ login: ev.status || null, loginErr: ev.err || null });
      case 'probe_start':
        // One probe at a time; retrying is always a new click, never a loop.
        return s.probe === 'busy' ? s : to({ probe: 'busy', probeErr: null });
      case 'probe_result': {
        if (s.probe !== 'busy') return s;
        const r = ev.result || {};
        // Informational only: the probe can say the alert was asked for, never that an AC answered.
        return r.ok ? to({ probe: 'asked', probeErr: null }) : to({ probe: 'failed', probeErr: r.err || {} });
      }
      default:
        return s;
    }
  }

  function onboardingProgress(s) {
    return { step: ONBOARDING_STEPS.indexOf(s.step) + 1, total: ONBOARDING_STEPS.length };
  }

  // What the primary button does on the current step.
  function onboardingPrimary(s) {
    if (s.step === 'welcome') return 'start';
    if (s.step === 'login') return (s.login === 'enabled' || s.login === 'requires_approval') && !s.loginErr ? 'continue' : 'enable';
    if (s.step === 'network') return s.probe === 'failed' ? 'retry' : s.probe === 'asked' ? 'continue' : 'allow';
    return 'setup';
  }

  // Locale key of the line under a login item control (onboarding and Settings), or null.
  function loginNote(status, err) {
    if (err && err.detail) return 'error.detail.' + err.detail;
    if (status === 'enabled') return 'login.status.enabled';
    if (status === 'requires_approval') return 'login.status.requires_approval';
    return null;
  }

  // Errors from the app copy itself (not a bundle, run from the disk image): nothing to toggle.
  const LOGIN_CHECK_ERRORS = ['login_item_not_bundled', 'login_item_not_installed'];

  // The Settings switch. `busy`: a read or a change is in flight; `want`: the value the user just
  // asked for (shown right away, the reply has the truth). not_found without an error stays
  // usable: macOS can report it before the first registration.
  function loginSwitch(status, err, busy, want) {
    const on = busy && typeof want === 'boolean' ? want : status === 'enabled' || status === 'requires_approval';
    const blocked = !!(err && LOGIN_CHECK_ERRORS.indexOf(err.detail) >= 0);
    return { on: on, disabled: !!busy || blocked };
  }

  // Requests to send each time the popover is shown, for the current view: the login item state
  // can change in System Settings while the popover is hidden.
  function showRequests(view) {
    if (view === 'setup') return [{ type: 'setup_get' }, { type: 'login_item_get' }];
    if (view === 'onboarding') return [{ type: 'login_item_get' }];
    return [];
  }

  window.acbarLogic = {
    scanInit: scanInit,
    scanReduce: scanReduce,
    discoveredRows: discoveredRows,
    toggleHubId: toggleHubId,
    hubsRequest: hubsRequest,
    discoverRequest: discoverRequest,
    scanOnReopen: scanOnReopen,
    cloudInit: cloudInit,
    cloudReduce: cloudReduce,
    cloudReady: cloudReady,
    cloudRequest: cloudRequest,
    cloudOwn: cloudOwn,
    cloudCooldown: cloudCooldown,
    cloudCheck: cloudCheck,
    cloudMessage: cloudMessage,
    onboardingInit: onboardingInit,
    onboardingReduce: onboardingReduce,
    onboardingProgress: onboardingProgress,
    onboardingPrimary: onboardingPrimary,
    loginNote: loginNote,
    loginSwitch: loginSwitch,
    showRequests: showRequests,
    MIN_TEMP: MIN_TEMP,
    MAX_TEMP: MAX_TEMP,
    FANS: FANS,
    errorAction: errorAction,
    clearResolvedErrors: clearResolvedErrors,
    listState: listState,
    pluralKey: pluralKey,
    summaryText: summaryText,
    parseHubIds: parseHubIds,
    validateField: validateField,
    validateForm: validateForm,
    buildSaveRequest: buildSaveRequest,
    fieldForDetail: fieldForDetail,
    remotesFromConfig: remotesFromConfig,
    mergeRemotes: mergeRemotes,
    clampTemp: clampTemp,
    commandMessage: commandMessage,
    createTempDebouncer: createTempDebouncer,
    createHeightReporter: createHeightReporter,
    overlayViews: overlayViews,
    applyCommand: applyCommand,
    sentAt: sentAt,
    rowVariant: rowVariant,
    errorKey: errorKey,
    HINT_TOKENS: HINT_TOKENS,
    PER_KIND_HINT_TOKENS: PER_KIND_HINT_TOKENS,
    hintKey: hintKey,
    errorAnnouncement: errorAnnouncement,
  };
})();
