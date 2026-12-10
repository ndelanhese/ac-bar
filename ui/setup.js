// Setup screen controller (second view of the popover). Exposed as window.acbarSetup.create.
// Host -> JS (routed by app.js): onSetup(view), onRemotes(result), onSetupResult(result),
// onDiscovered(result), onHubs(result), onMideaCloud(result).
// JS -> host: setup_get, setup_close, setup_load_remotes, setup_save, discover_midea, tuya_list_hubs,
// midea_cloud_fetch.
// Secrets go to the host once, on Load remotes / Find my hubs / Get token and key / Save; the host
// only ever answers with set/unset/unknown states. The Midea password field is emptied as soon as
// it is sent, and the fetched token and key never come back: the host keeps them for Save.
(function () {
  const L = window.acbarLogic;

  function create(opts) {
    const t = window.i18n.t;
    const post = opts.post;
    const $ = function (id) { return document.getElementById(id); };
    const els = {
      form: $('view-setup'),
      body: $('setup-body'),
      banner: $('setup-banner'),
      region: $('f-region'),
      load: $('load-remotes'),
      remotesStatus: $('remotes-status'),
      remotes: $('remotes'),
      rooms: $('rooms'),
      roomsEmpty: $('rooms-empty'),
      save: $('setup-save'),
      status: $('setup-status'),
      findAc: $('find-ac'),
      findAcLabel: $('find-ac-label'),
      findAcStatus: $('find-ac-status'),
      foundAcs: $('found-acs'),
      manual: $('midea-manual'),
      manualBtn: $('midea-manual-btn'),
      findHubs: $('find-hubs'),
      findHubsStatus: $('find-hubs-status'),
      foundHubs: $('found-hubs'),
      cloudGet: $('cloud-get'),
      cloudGetLabel: $('cloud-get-label'),
      cloudStatus: $('cloud-status'),
      cloudMore: $('cloud-more'),
      cloudRegion: $('f-cloud-region'),
      keys: $('midea-keys'),
      keysBtn: $('cloud-manual-btn'),
    };
    const inputs = {
      'midea.host': $('f-host'),
      'midea.device_id': $('f-device'),
      'midea.token': $('f-token'),
      'midea.key': $('f-key'),
      'tuya.access_id': $('f-access-id'),
      'tuya.access_secret': $('f-access-secret'),
      'tuya.hub_ids': $('f-hubs'),
      'midea.cloud_account': $('f-cloud-account'),
      'midea.cloud_password': $('f-cloud-password'),
    };

    // { midea_token: 'set' | 'unset' | 'unknown', ... }; {} (= unknown) until the host answers.
    let secretStates = {};
    let keychainError = null;
    let regions = [];
    let remotes = []; // [{hub_id, id, label, selected, name}]
    let mideaName = '';
    let hadMidea = false;
    let loaded = false; // the form was filled from the host at least once
    let dirty = false; // unsaved edits: a later onSetup must not overwrite them
    let busy = { load: false, save: false };
    const touched = {}; // field -> true once blurred (errors show after the first blur)
    let configMidea = null; // the Midea unit in config.toml (for the "already set up" marker)
    let manualOpen = false; // "Enter manually" was used
    let acScan = L.scanInit();
    let hubScan = L.scanInit();
    const SCAN_TIMEOUT_MS = 15000; // the host bounds a scan at 3 s; this only catches a lost reply
    const scanTimers = {};
    let scanSeq = 0; // request ids: a reply must echo the one in flight
    let cloud = L.cloudInit(); // "Get token and key": the keys themselves stay in the host
    let keysOpen = false; // "Enter token and key manually" was used

    // First key in `keys` that the locale has, else the last one (t falls back to the key).
    function tx(keys, params) {
      for (let i = 0; i < keys.length - 1; i++) {
        const s = t(keys[i], params);
        if (s !== keys[i]) return s;
      }
      return t(keys[keys.length - 1], params);
    }

    function errorText(err) {
      const e = err || {};
      return tx(['error.detail.' + e.detail, L.errorKey(e)]);
    }

    // ---------- Form model ----------

    function readForm() {
      const v = function (f) { return inputs[f].value; };
      return {
        region: els.region.value,
        midea: { name: mideaName, host: v('midea.host'), device_id: v('midea.device_id'), token: v('midea.token'), key: v('midea.key'), cloud: L.cloudReady(cloud) },
        tuya: { access_id: v('tuya.access_id'), access_secret: v('tuya.access_secret'), hub_ids: v('tuya.hub_ids') },
        remotes: remotes,
      };
    }

    function showMideaRoom() {
      const f = readForm();
      return hadMidea || ['host', 'device_id', 'token', 'key'].some(function (k) { return f.midea[k].trim() !== ''; });
    }

    // ---------- Field errors ----------

    function rowFor(field) {
      return els.form.querySelector('[data-field="' + field + '"]');
    }

    function setFieldError(field, token) {
      const row = rowFor(field);
      if (!row) return;
      const input = row.querySelector('input, select');
      const err = row.querySelector('.f-error');
      row.classList.toggle('is-invalid', !!token);
      if (input) input.setAttribute('aria-invalid', String(!!token));
      if (err) {
        err.hidden = !token;
        if (token) err.textContent = errorText({ detail: token, code: 'invalid' });
      }
    }

    // Same rules as Save (a section left completely empty is not an error).
    function validateOne(field) {
      const all = L.validateForm(readForm(), secretStates);
      const token = Object.prototype.hasOwnProperty.call(all, field) ? all[field] : null;
      setFieldError(field, token);
      return token;
    }

    function onFieldBlur(e) {
      const row = e.target.closest('[data-field]');
      if (!row || !e.target.matches('input, select')) return;
      const field = row.dataset.field;
      if (field === 'tuya.hub_ids' && !e.target.value.trim()) return setFieldError(field, null);
      touched[field] = true;
      if (field === 'tuya.hub_ids') {
        setFieldError(field, L.validateField(field, e.target.value, { secrets: secretStates }));
        return;
      }
      validateOne(field);
    }

    // Reward early: once a field shows an error, re-check it as the user types.
    function onFieldInput(e) {
      const row = e.target.closest('[data-field]');
      if (!row) return;
      dirty = true;
      els.status.textContent = '';
      els.status.classList.remove('is-error', 'is-ok');
      const field = row.dataset.field;
      if (row.classList.contains('is-invalid')) {
        if (field === 'tuya.hub_ids') setFieldError(field, L.validateField(field, e.target.value, { secrets: secretStates }));
        else validateOne(field);
      }
      if (field.indexOf('midea.') === 0) renderRooms();
      // Fetched keys belong to one unit; typing a token by hand replaces them.
      if (field === 'midea.host' || field === 'midea.device_id') resetCloud();
      if ((field === 'midea.token' || field === 'midea.key') && L.cloudReady(cloud)) resetCloud();
    }

    // ---------- Secrets ----------

    // Under a secret whose state is unknown: "leave blank to keep it", plus the banner's
    // actionable Keychain text when the Keychain failed (created on first need).
    function keychainNote(row, input) {
      let note = row.querySelector('.f-keychain');
      if (!note) {
        note = document.createElement('p');
        note.className = 'f-hint f-keychain';
        note.id = input.id + '-kc';
        row.insertBefore(note, row.querySelector('.f-error'));
        input.setAttribute('aria-describedby', (input.getAttribute('aria-describedby') || '') + ' ' + note.id);
      }
      return note;
    }

    function renderSecretPlaceholders() {
      els.form.querySelectorAll('[data-secret]').forEach(function (row) {
        const input = row.querySelector('input');
        const state = secretStates[row.dataset.secret] || 'unknown';
        const ready = L.cloudReady(cloud) && row.dataset.secret.indexOf('midea_') === 0;
        row.classList.toggle('is-saved', state === 'set');
        row.classList.toggle('is-ready', ready);
        if (ready) input.setAttribute('placeholder', t('setup.cloud.ready_field'));
        else if (state === 'set') input.setAttribute('placeholder', t('setup.secret.saved'));
        else if (state === 'unknown') input.setAttribute('placeholder', t('setup.secret.unknown_short'));
        else input.removeAttribute('placeholder');
        const showNote = state === 'unknown' && !ready;
        if (showNote || row.querySelector('.f-keychain')) {
          const note = keychainNote(row, input);
          note.hidden = !showNote;
          note.textContent = !showNote ? ''
            : t('setup.secret.unknown') + (keychainError ? ' ' + errorText(keychainError) : '');
        }
      });
    }

    function wireReveal(btn) {
      const input = $(btn.getAttribute('aria-controls'));
      const label = els.form.querySelector('label[for="' + input.id + '"]');
      const name = function () { return t('setup.secret.toggle', { field: label ? label.textContent : '' }); };
      btn.setAttribute('aria-label', name());
      btn.setAttribute('title', name());
      btn.addEventListener('click', function () {
        const show = input.type === 'password';
        input.type = show ? 'text' : 'password';
        btn.setAttribute('aria-pressed', String(show));
        btn.querySelector('use').setAttribute('href', show ? '#i-eye-off' : '#i-eye');
      });
    }

    // The own-account password never outlives the screen: cleared on close and on hide too.
    function forgetPassword() {
      inputs['midea.cloud_password'].value = '';
    }

    function hideSecrets() {
      els.form.querySelectorAll('.reveal').forEach(function (btn) {
        const input = $(btn.getAttribute('aria-controls'));
        input.type = 'password';
        btn.setAttribute('aria-pressed', 'false');
        btn.querySelector('use').setAttribute('href', '#i-eye');
      });
    }

    // ---------- Regions ----------

    function renderRegions(current) {
      els.region.textContent = '';
      const list = regions.slice();
      const known = list.some(function (r) { return r.url === current; });
      regions.forEach(function (r) {
        const o = document.createElement('option');
        o.value = r.url;
        o.textContent = t('setup.region.' + r.id);
        els.region.appendChild(o);
      });
      if (current && !known) {
        // A custom endpoint from config.toml stays selectable (the host accepts it too).
        const o = document.createElement('option');
        o.value = current;
        o.textContent = t('setup.region.custom', { url: current });
        els.region.appendChild(o);
      }
      if (current) els.region.value = current;
    }

    // ---------- Remotes and rooms ----------

    function hubCount() {
      const hubs = {};
      remotes.forEach(function (r) { hubs[r.hub_id] = true; });
      return Object.keys(hubs).length;
    }

    function renderRemotes() {
      els.remotes.textContent = '';
      els.remotes.hidden = remotes.length === 0;
      const multiHub = hubCount() > 1;
      remotes.forEach(function (r) {
        const li = document.createElement('li');
        li.className = 'remote';
        const label = document.createElement('label');
        label.className = 'remote-row';
        const box = document.createElement('input');
        box.type = 'checkbox';
        box.className = 'check';
        box.checked = r.selected;
        box.addEventListener('change', function () {
          r.selected = box.checked;
          dirty = true;
          renderRooms();
        });
        const icon = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
        icon.setAttribute('class', 'icon remote-icon');
        icon.setAttribute('aria-hidden', 'true');
        const use = document.createElementNS('http://www.w3.org/2000/svg', 'use');
        use.setAttribute('href', '#i-remote');
        icon.appendChild(use);
        const text = document.createElement('span');
        text.className = 'remote-text';
        const name = document.createElement('span');
        name.className = 'remote-name';
        name.textContent = r.label;
        text.appendChild(name);
        if (multiHub) {
          const meta = document.createElement('span');
          meta.className = 'remote-meta';
          meta.textContent = t('setup.remotes.hub', { hub: r.hub_id });
          text.appendChild(meta);
        }
        label.append(box, icon, text);
        li.appendChild(label);
        els.remotes.appendChild(li);
      });
    }

    function roomRow(field, labelText, value, onInput) {
      const row = document.createElement('div');
      row.className = 'frow';
      row.dataset.field = field;
      const id = 'room-' + field.replace(/[^A-Za-z0-9_-]/g, '_');
      const label = document.createElement('label');
      label.className = 'f-label';
      label.htmlFor = id;
      label.textContent = labelText;
      const input = document.createElement('input');
      input.className = 'f-input';
      input.id = id;
      input.type = 'text';
      input.maxLength = 64;
      input.autocomplete = 'off';
      input.value = value;
      input.setAttribute('aria-describedby', id + '-err');
      input.addEventListener('input', function () { onInput(input.value); });
      const err = document.createElement('p');
      err.className = 'f-error';
      err.id = id + '-err';
      err.hidden = true;
      row.append(label, input, err);
      return row;
    }

    // Rebuilt only when the set of rooms changes, so focus and caret survive typing.
    let roomsKey = '';
    function renderRooms() {
      const items = [];
      if (showMideaRoom()) items.push('midea');
      remotes.forEach(function (r) { if (r.selected) items.push('remote:' + r.id); });
      els.roomsEmpty.hidden = items.length > 0;
      els.rooms.hidden = items.length === 0;
      const key = items.join('|') + '|' + remotes.map(function (r) { return r.label; }).join('|');
      if (key === roomsKey) return;
      roomsKey = key;
      els.rooms.textContent = '';
      items.forEach(function (item) {
        if (item === 'midea') {
          els.rooms.appendChild(roomRow('midea.name', t('ac.kind.midea'), mideaName, function (v) {
            mideaName = v;
            dirty = true;
            if (rowFor('midea.name').classList.contains('is-invalid')) validateOne('midea.name');
          }));
          return;
        }
        const r = remotes.find(function (x) { return 'remote:' + x.id === item; });
        els.rooms.appendChild(roomRow(item, r.label, r.name, function (v) {
          r.name = v;
          dirty = true;
          if (rowFor(item).classList.contains('is-invalid')) validateOne(item);
        }));
      });
    }

    // ---------- Status lines ----------

    function setStatus(el, text, kind) {
      el.textContent = text || '';
      el.classList.toggle('is-error', kind === 'error');
      el.classList.toggle('is-ok', kind === 'ok');
    }

    function setBusy(which, on) {
      busy[which] = on;
      const btn = { load: els.load, save: els.save, findAc: els.findAc, findHubs: els.findHubs, cloudGet: els.cloudGet }[which];
      btn.classList.toggle('is-busy', on);
      btn.setAttribute('aria-busy', String(on));
      btn.setAttribute('aria-disabled', String(on));
    }

    // ---------- Actions ----------

    function loadRemotes() {
      if (busy.load) return;
      const f = readForm();
      const ctx = { secrets: secretStates };
      const errs = {
        'tuya.access_id': L.validateField('tuya.access_id', f.tuya.access_id, ctx),
        'tuya.access_secret': L.validateField('tuya.access_secret', f.tuya.access_secret, ctx),
        'tuya.hub_ids': L.validateField('tuya.hub_ids', f.tuya.hub_ids, ctx),
      };
      let first = null;
      Object.keys(errs).forEach(function (k) {
        setFieldError(k, errs[k]);
        if (errs[k] && !first) first = k;
      });
      if (first) {
        inputs[first].focus();
        return;
      }
      const msg = { type: 'setup_load_remotes', base_url: f.region, hub_ids: L.parseHubIds(f.tuya.hub_ids) };
      if (f.tuya.access_id.trim()) msg.access_id = f.tuya.access_id.trim();
      if (f.tuya.access_secret.trim()) msg.access_secret = f.tuya.access_secret.trim();
      setBusy('load', true);
      setStatus(els.remotesStatus, t('setup.loading_remotes'));
      post(msg);
    }

    // ---------- Find: Midea discovery ----------

    function renderManual() {
      const f = readForm();
      const show = manualOpen || hadMidea || !!(f.midea.host.trim() || f.midea.device_id.trim());
      els.manual.hidden = !show;
      els.manualBtn.hidden = show;
      els.manualBtn.setAttribute('aria-expanded', String(show));
    }

    // The request id of the new scan, or 0 when one is already running.
    function startScan(which) {
      const isAc = which === 'findAc';
      const s = isAc ? acScan : hubScan;
      const id = ++scanSeq;
      const next = L.scanReduce(s, { type: 'start', id: id });
      if (next === s) return 0; // one at a time
      if (isAc) acScan = next; else hubScan = next;
      setBusy(which, true);
      clearTimeout(scanTimers[which]);
      scanTimers[which] = setTimeout(function () {
        if (isAc) onDiscovered(null, true); else onHubs(null, true);
      }, SCAN_TIMEOUT_MS);
      return id;
    }

    function findAc() {
      const id = startScan('findAc');
      if (!id) return;
      els.foundAcs.hidden = true;
      setStatus(els.findAcStatus, t('setup.discover.scanning'));
      renderManual();
      opts.measure();
      post(L.discoverRequest(id));
    }

    function pickAc(row) {
      inputs['midea.host'].value = row.host;
      inputs['midea.device_id'].value = row.device_id;
      dirty = true; // a programmatic fill fires no input event: keep it across setup_get
      setFieldError('midea.host', null);
      setFieldError('midea.device_id', null);
      renderManual();
      renderRooms();
      resetCloud();
      setStatus(els.findAcStatus, t('setup.discover.filled'), 'ok');
      opts.measure();
    }

    function renderFoundAcs() {
      const rows = L.discoveredRows(acScan.items, configMidea);
      els.foundAcs.textContent = '';
      els.foundAcs.hidden = rows.length === 0;
      const current = inputs['midea.device_id'].value.trim();
      rows.forEach(function (r) {
        const li = document.createElement('li');
        li.className = 'remote';
        const label = document.createElement('label');
        label.className = 'remote-row';
        const radio = document.createElement('input');
        radio.type = 'radio';
        radio.name = 'found-ac';
        radio.className = 'check';
        radio.checked = r.device_id === current;
        radio.addEventListener('change', function () { if (radio.checked) pickAc(r); });
        const text = document.createElement('span');
        text.className = 'remote-text';
        const name = document.createElement('span');
        name.className = 'remote-name';
        name.textContent = t('setup.discover.unit');
        const meta = document.createElement('span');
        meta.className = 'remote-meta';
        meta.textContent = t('setup.discover.meta', { host: r.host, id: r.device_id });
        const head = document.createElement('span');
        head.className = 'found-head';
        head.appendChild(name);
        if (r.configured) {
          const badge = document.createElement('span');
          badge.className = 'found-badge';
          badge.textContent = t('setup.discover.configured');
          head.appendChild(badge);
        }
        text.append(head, meta);
        label.append(radio, text);
        li.appendChild(label);
        els.foundAcs.appendChild(li);
      });
    }

    function scanText(s, prefix, kind) {
      const lang = document.documentElement.lang || 'en';
      if (s.phase === 'done') {
        const n = s.items.length;
        return [t(L.pluralKey(prefix + '.found', lang, n), { count: new Intl.NumberFormat(lang).format(n) }), 'ok'];
      }
      if (s.phase === 'none') return [t(prefix + '.none'), null];
      if (s.phase === 'failed') {
        const e = s.err || {};
        const fallback = kind === 'midea' ? 'setup.discover.error' : 'setup.hubs.error.' + e.code;
        const msg = tx(['error.detail.' + e.detail, fallback, 'setup.remotes.error.' + e.code, L.errorKey(e)]);
        const hint = L.hintKey(e, kind === 'midea' ? 'midea' : 'tuya_ir');
        return [hint ? msg + ' ' + t(hint) : msg, 'error'];
      }
      return ['', null];
    }

    // `timedOut`: no reply within SCAN_TIMEOUT_MS (a later reply is then dropped).
    function onDiscovered(result, timedOut) {
      const next = L.scanReduce(acScan, timedOut ? { type: 'timeout' } : { type: 'result', result: result });
      if (next === acScan) return;
      acScan = next;
      clearTimeout(scanTimers.findAc);
      setBusy('findAc', false);
      els.findAcLabel.textContent = t('setup.discover.again');
      renderFoundAcs();
      const st = scanText(acScan, 'setup.discover', 'midea');
      setStatus(els.findAcStatus, st[0], st[1]);
      renderManual();
      opts.measure();
    }

    // ---------- Get token and key (Midea cloud) ----------

    function renderKeys() {
      els.keys.hidden = !keysOpen;
      els.keysBtn.hidden = keysOpen;
      els.keysBtn.setAttribute('aria-expanded', String(keysOpen));
    }

    function openKeys() {
      keysOpen = true;
      renderKeys();
    }

    function cloudText() {
      if (cloud.phase === 'busy') return [t('setup.cloud.loading'), null];
      if (cloud.phase === 'ready') return [t('setup.cloud.ready'), 'ok'];
      if (cloud.phase === 'failed') {
        const m = L.cloudMessage(cloud.err, cloud.lan, cloud.own);
        const wait = L.cloudCooldown(cloud, Date.now());
        const cool = wait ? t('setup.cloud.cooldown', { seconds: wait }) : '';
        // Field problems are shown under the field itself.
        if (L.fieldForDetail(cloud.err && cloud.err.detail)) return [cool, cool ? 'error' : null];
        const msg = tx(m.keys) + (m.hint ? ' ' + t(m.hint) : '') + (cool ? ' ' + cool : '');
        return [msg, 'error'];
      }
      return ['', null];
    }

    function renderCloud() {
      const again = cloud.phase === 'ready' || cloud.phase === 'failed';
      els.cloudGetLabel.textContent = t(again ? 'setup.cloud.again' : 'setup.cloud.get');
      // Once the keys wait for Save, Save is the main action here.
      const ready = L.cloudReady(cloud);
      els.cloudGet.classList.toggle('primary-btn', !ready);
      els.cloudGet.classList.toggle('pill-btn', ready);
      const st = cloudText();
      setStatus(els.cloudStatus, st[0], st[1]);
      renderSecretPlaceholders();
      opts.measure();
    }

    // Forget fetched keys (another unit, typed by hand, saved, setup reopened); a reply still on
    // its way is then dropped.
    function resetCloud() {
      const next = L.cloudReduce(cloud, { type: 'reset' });
      if (next === cloud) return;
      cloud = next;
      clearTimeout(scanTimers.cloudGet);
      setBusy('cloudGet', false);
      renderCloud();
    }

    function getKeys() {
      const f = readForm();
      const account = inputs['midea.cloud_account'].value;
      const password = inputs['midea.cloud_password'].value;
      const errs = L.cloudCheck(f, account, password);
      setFieldError('midea.cloud_account', errs['midea.cloud_account'] || null);
      setFieldError('midea.cloud_password', errs['midea.cloud_password'] || null);
      if (errs.unit) {
        setStatus(els.cloudStatus, t('setup.cloud.need_unit'), 'error');
        els.findAc.focus();
        return;
      }
      const first = ['midea.cloud_account', 'midea.cloud_password'].find(function (k) { return errs[k]; });
      if (first) {
        setStatus(els.cloudStatus, '');
        els.cloudMore.open = true;
        inputs[first].focus();
        return;
      }
      const own = L.cloudOwn(account, password);
      const wait = own ? L.cloudCooldown(cloud, Date.now()) : 0;
      if (wait) {
        setStatus(els.cloudStatus, t('setup.cloud.cooldown', { seconds: wait }), 'error');
        return;
      }
      const id = ++scanSeq;
      const next = L.cloudReduce(cloud, { type: 'start', id: id, own: own, now: Date.now() });
      if (next === cloud) return; // one at a time
      cloud = next;
      setBusy('cloudGet', true);
      clearTimeout(scanTimers.cloudGet);
      scanTimers.cloudGet = setTimeout(function () { onMideaCloud(null, true); }, SCAN_TIMEOUT_MS);
      post(L.cloudRequest(f, { region: els.cloudRegion.value, account: account, password: password }, id));
      // Sent once: the password is not kept here either.
      inputs['midea.cloud_password'].value = '';
      renderCloud();
    }

    function onMideaCloud(result, timedOut) {
      const next = L.cloudReduce(cloud, timedOut ? { type: 'timeout' } : { type: 'result', result: result, now: Date.now() });
      if (next === cloud) return;
      cloud = next;
      clearTimeout(scanTimers.cloudGet);
      setBusy('cloudGet', false);
      inputs['midea.cloud_password'].value = '';
      const wait = L.cloudCooldown(cloud, Date.now());
      clearTimeout(scanTimers.cloudCool);
      // Drop the "try again in" line once the wait is over (one update, not a ticking count).
      if (wait) scanTimers.cloudCool = setTimeout(renderCloud, wait * 1000 + 50);
      if (cloud.phase === 'ready') {
        setFieldError('midea.token', null);
        setFieldError('midea.key', null);
        els.save.focus(); // the next step; the result itself is announced by the status line
      }
      const field = cloud.phase === 'failed' ? L.fieldForDetail(cloud.err && cloud.err.detail) : null;
      if (field === 'midea.cloud_account' || field === 'midea.cloud_password') {
        setFieldError(field, cloud.err.detail);
        els.cloudMore.open = true;
        inputs[field].focus();
      }
      if (field === 'midea.host' || field === 'midea.device_id') {
        manualOpen = true;
        renderManual();
        setFieldError(field, cloud.err.detail);
      }
      renderCloud();
    }

    // ---------- Find: Tuya hubs ----------

    function findHubs() {
      const f = readForm();
      const ctx = { secrets: secretStates };
      const errs = {
        'tuya.access_id': L.validateField('tuya.access_id', f.tuya.access_id, ctx),
        'tuya.access_secret': L.validateField('tuya.access_secret', f.tuya.access_secret, ctx),
      };
      let first = null;
      Object.keys(errs).forEach(function (k) {
        setFieldError(k, errs[k]);
        if (errs[k] && !first) first = k;
      });
      if (first) {
        inputs[first].focus();
        return;
      }
      const id = startScan('findHubs');
      if (!id) return;
      els.foundHubs.hidden = true;
      setStatus(els.findHubsStatus, t('setup.hubs.loading'));
      opts.measure();
      post(L.hubsRequest(f, id));
    }

    function renderFoundHubs() {
      els.foundHubs.textContent = '';
      const hubs = hubScan.items.filter(function (h) { return h && typeof h.id === 'string'; });
      els.foundHubs.hidden = hubs.length === 0;
      const chosen = L.parseHubIds(inputs['tuya.hub_ids'].value);
      hubs.forEach(function (h) {
        const li = document.createElement('li');
        li.className = 'remote';
        const label = document.createElement('label');
        label.className = 'remote-row';
        const box = document.createElement('input');
        box.type = 'checkbox';
        box.className = 'check';
        box.checked = chosen.indexOf(h.id) >= 0;
        box.addEventListener('change', function () {
          const input = inputs['tuya.hub_ids'];
          input.value = L.toggleHubId(input.value, h.id, box.checked);
          box.checked = L.parseHubIds(input.value).indexOf(h.id) >= 0; // a fifth hub is refused
          dirty = true;
          setFieldError('tuya.hub_ids', input.value.trim() ? L.validateField('tuya.hub_ids', input.value, { secrets: secretStates }) : null);
        });
        const icon = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
        icon.setAttribute('class', 'icon remote-icon');
        icon.setAttribute('aria-hidden', 'true');
        const use = document.createElementNS('http://www.w3.org/2000/svg', 'use');
        use.setAttribute('href', '#i-remote');
        icon.appendChild(use);
        const text = document.createElement('span');
        text.className = 'remote-text';
        const name = document.createElement('span');
        name.className = 'remote-name';
        name.textContent = h.name || h.id;
        const meta = document.createElement('span');
        meta.className = 'remote-meta';
        meta.textContent = h.online ? h.id : t('setup.hubs.offline_meta', { id: h.id });
        text.append(name, meta);
        label.append(box, icon, text);
        li.appendChild(label);
        els.foundHubs.appendChild(li);
      });
    }

    function onHubs(result, timedOut) {
      const next = L.scanReduce(hubScan, timedOut ? { type: 'timeout' } : { type: 'result', result: result });
      if (next === hubScan) return;
      hubScan = next;
      clearTimeout(scanTimers.findHubs);
      setBusy('findHubs', false);
      // One hub and none typed yet: choose it (the user can still uncheck it).
      const input = inputs['tuya.hub_ids'];
      if (hubScan.items.length === 1 && !input.value.trim() && typeof hubScan.items[0].id === 'string') {
        input.value = hubScan.items[0].id;
        dirty = true;
        setFieldError('tuya.hub_ids', null);
      }
      renderFoundHubs();
      const e = hubScan.err || {};
      const field = hubScan.phase === 'failed' ? L.fieldForDetail(e.detail) : null;
      if (field) setFieldError(field, e.detail);
      const st = scanText(hubScan, 'setup.hubs', 'tuya_ir');
      setStatus(els.findHubsStatus, st[0], st[1]);
      opts.measure();
    }

    function save() {
      if (busy.save || busy.load) return;
      const f = readForm();
      const errs = L.validateForm(f, secretStates);
      els.form.querySelectorAll('[data-field]').forEach(function (row) {
        const field = row.dataset.field;
        if (field !== 'tuya.hub_ids') setFieldError(field, errs[field] || null);
      });
      const fields = Object.keys(errs);
      if (errs['midea.host'] || errs['midea.device_id']) {
        manualOpen = true;
        renderManual();
      }
      if (errs['midea.token'] || errs['midea.key']) openKeys();
      if (fields.length) {
        setStatus(els.status, t('setup.fix_fields'), 'error');
        // First invalid field in reading order, not in validation order.
        const input = els.form.querySelector('.frow.is-invalid input, .frow.is-invalid select');
        if (input) {
          input.focus();
          input.scrollIntoView({ block: 'nearest' });
        }
        return;
      }
      setBusy('save', true);
      setStatus(els.status, t('setup.saving'));
      post(L.buildSaveRequest(f));
    }

    // ---------- Host replies ----------

    // Setup opened again: with no unsaved edits, old Find results describe a network that may
    // have changed, so they go (a reply still on its way is then ignored).
    function reopenScans() {
      acScan = L.scanOnReopen(acScan, dirty);
      hubScan = L.scanOnReopen(hubScan, dirty);
      if (dirty) return;
      ['findAc', 'findHubs'].forEach(function (w) {
        clearTimeout(scanTimers[w]);
        setBusy(w, false);
      });
      els.findAcLabel.textContent = t('setup.discover.find');
      els.foundAcs.textContent = '';
      els.foundAcs.hidden = true;
      els.foundHubs.textContent = '';
      els.foundHubs.hidden = true;
      setStatus(els.findAcStatus, '');
      setStatus(els.findHubsStatus, '');
    }

    function fill(cfg) {
      const m = cfg.midea;
      hadMidea = !!m;
      configMidea = m || null;
      mideaName = m ? m.name : '';
      inputs['midea.host'].value = m ? m.host : '';
      inputs['midea.device_id'].value = m ? m.device_id : '';
      els.form.querySelectorAll('[data-secret] input').forEach(function (i) { i.value = ''; });
      const hubs = [];
      (cfg.tuya || []).forEach(function (a) { if (hubs.indexOf(a.hub_id) < 0) hubs.push(a.hub_id); });
      inputs['tuya.hub_ids'].value = hubs.join(', ');
      remotes = L.remotesFromConfig(cfg);
      renderRegions(cfg.tuya_base_url);
      renderRemotes();
      setStatus(els.remotesStatus, '');
    }

    function onSetup(view) {
      const v = view || {};
      secretStates = v.secrets || {};
      keychainError = v.keychain_error || null;
      regions = v.regions || [];
      if (!dirty || !loaded) {
        fill((v && v.config) || {});
        loaded = true;
        dirty = false;
      }
      renderSecretPlaceholders();
      renderRooms();
      renderManual();
      // One banner, most important first: demo, unreadable config, Keychain problem.
      let banner = '';
      if (v.demo) banner = t('setup.demo');
      else if (v.config_error) banner = t('setup.config_error');
      else if (v.keychain_error) banner = errorText(v.keychain_error);
      els.banner.hidden = !banner;
      els.banner.textContent = banner;
      opts.measure();
    }

    function onRemotes(result) {
      setBusy('load', false);
      const r = result || {};
      if (r.ok) {
        remotes = L.mergeRemotes(remotes, r.ok);
        renderRemotes();
        renderRooms();
        const n = r.ok.length;
        const text = n
          ? t(L.pluralKey('setup.remotes.found', document.documentElement.lang || 'en', n), { count: new Intl.NumberFormat(document.documentElement.lang || 'en').format(n) })
          : t('setup.remotes.none');
        setStatus(els.remotesStatus, text, n ? 'ok' : null);
      } else {
        const e = r.err || {};
        const field = L.fieldForDetail(e.detail);
        if (field) setFieldError(field, e.detail);
        const hint = L.hintKey(e, 'tuya_ir'); // Load remotes talks to the Tuya cloud
        const msg = tx(['error.detail.' + e.detail, 'setup.remotes.error.' + e.code, L.errorKey(e)]);
        setStatus(els.remotesStatus, hint ? msg + ' ' + t(hint) : msg, 'error');
      }
      opts.measure();
    }

    function onSetupResult(result) {
      setBusy('save', false);
      const r = result || {};
      if (r.ok) {
        // Fetched keys are in the Keychain now (the host dropped its copy).
        if (L.cloudReady(cloud)) {
          secretStates.midea_token = 'set';
          secretStates.midea_key = 'set';
        }
        resetCloud();
        // Typed secrets are now in the Keychain: forget them here.
        Object.keys(inputs).forEach(function (k) {
          const input = inputs[k];
          const row = input.closest('[data-secret]');
          if (row && input.value.trim()) {
            secretStates[row.dataset.secret] = 'set';
            input.value = '';
          }
        });
        hideSecrets();
        renderSecretPlaceholders();
        dirty = false;
        setStatus(els.status, t('setup.saved'), 'ok');
        opts.onSaved(t('setup.saved'));
        return;
      }
      const e = r.err || {};
      if (e.detail === 'midea_cloud_expired') {
        // The host no longer holds the fetched keys: get them again.
        resetCloud();
        setStatus(els.cloudStatus, errorText(e), 'error');
        els.cloudGet.focus();
      }
      const field = L.fieldForDetail(e.detail);
      if (field === 'midea.host' || field === 'midea.device_id') {
        manualOpen = true;
        renderManual();
      }
      if (field === 'midea.token' || field === 'midea.key') openKeys();
      if (field) {
        setFieldError(field, e.detail);
        const input = rowFor(field) && rowFor(field).querySelector('input, select');
        if (input) input.focus();
      }
      setStatus(els.status, errorText(e), 'error');
    }

    // ---------- Wiring ----------

    els.form.addEventListener('focusout', onFieldBlur);
    els.form.addEventListener('input', onFieldInput);
    els.form.addEventListener('submit', function (e) {
      e.preventDefault();
      save();
    });
    els.region.addEventListener('change', function () { dirty = true; });
    els.load.addEventListener('click', loadRemotes);
    els.findAc.addEventListener('click', findAc);
    els.findHubs.addEventListener('click', findHubs);
    els.cloudGet.addEventListener('click', getKeys);
    els.keysBtn.addEventListener('click', function () {
      openKeys();
      inputs['midea.token'].focus();
      opts.measure();
    });
    els.manualBtn.addEventListener('click', function () {
      manualOpen = true;
      renderManual();
      inputs['midea.host'].focus();
      opts.measure();
    });
    // Keep focus (and any blur-triggered error lines) where they are on press: otherwise a
    // layout shift between mousedown and mouseup moves the button and the click is lost.
    [els.load, els.save, els.findAc, els.findHubs, els.cloudGet].forEach(function (b) {
      b.addEventListener('mousedown', function (e) { e.preventDefault(); });
    });
    els.form.querySelectorAll('.reveal').forEach(wireReveal);
    // Disclosures change the popover's height.
    els.form.querySelectorAll('details').forEach(function (d) {
      d.addEventListener('toggle', function () { opts.measure(); });
    });

    return {
      open: function () {
        hideSecrets();
        reopenScans();
        // The host forgot fetched keys when setup closed (and disowns a fetch still running).
        resetCloud();
        setStatus(els.cloudStatus, '');
        inputs['midea.cloud_password'].value = '';
        // Rows with a typed token or key stay visible so nothing is sent unseen.
        keysOpen = !!(inputs['midea.token'].value || inputs['midea.key'].value);
        renderKeys();
        setStatus(els.status, '');
        post({ type: 'setup_get' });
      },
      onSetup: onSetup,
      onRemotes: onRemotes,
      onSetupResult: onSetupResult,
      onDiscovered: function (r) { onDiscovered(r, false); },
      onHubs: function (r) { onHubs(r, false); },
      onMideaCloud: function (r) { onMideaCloud(r, false); },
      forgetPassword: forgetPassword,
      // Locale changed (onInit after the view was built): refresh generated labels.
      relabel: function () {
        els.form.querySelectorAll('.reveal').forEach(function (btn) {
          const input = $(btn.getAttribute('aria-controls'));
          const label = els.form.querySelector('label[for="' + input.id + '"]');
          const name = t('setup.secret.toggle', { field: label ? label.textContent : '' });
          btn.setAttribute('aria-label', name);
          btn.setAttribute('title', name);
        });
        renderSecretPlaceholders();
        if (regions.length) renderRegions(els.region.value);
        roomsKey = '';
        renderRooms();
        if (acScan.phase !== 'idle' && acScan.phase !== 'busy') {
          els.findAcLabel.textContent = t('setup.discover.again');
          renderFoundAcs();
          const a = scanText(acScan, 'setup.discover', 'midea');
          setStatus(els.findAcStatus, a[0], a[1]);
        }
        renderCloud();
        if (hubScan.phase !== 'idle' && hubScan.phase !== 'busy') {
          renderFoundHubs();
          const h = scanText(hubScan, 'setup.hubs', 'tuya_ir');
          setStatus(els.findHubsStatus, h[0], h[1]);
        }
      },
      isBusy: function () { return busy.save || busy.load; },
      hideSecrets: hideSecrets,
    };
  }

  window.acbarSetup = { create: create };
})();
