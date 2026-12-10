// Popover controller: renders AcView[] from the host and posts IPC messages back.
// Host -> JS: window.acbar.onInit / onState / onError / onShow (called on every show).
// JS -> host: window.ipc.postMessage(JSON.stringify(msg)); get_state, command, open_settings,
// hide, resize (natural content height, see ui/README.md).
(function () {
  const L = window.acbarLogic;
  const t = window.i18n.t;

  const els = {
    popover: document.getElementById('popover'),
    list: document.getElementById('list'),
    skeleton: document.getElementById('skeleton'),
    loading: document.getElementById('loading'),
    summary: document.getElementById('summary'),
    live: document.getElementById('live'),
    tpl: document.getElementById('card-tpl'),
  };

  let hostViews = null; // null = still loading; holds optimistic edits on top of host data
  let confirmed = {}; // acId -> last view as sent by the host (rollback target on onError)
  let openId = null;
  const errors = {}; // acId -> ErrorInfo from onError (inline notice)
  const cards = new Map(); // acId -> card element
  const shownTemp = {}; // acId -> last rendered temperature (for roll direction)

  function post(msg) {
    if (window.ipc) window.ipc.postMessage(JSON.stringify(msg));
  }

  // The host sizes the window to the content. The popover is capped at 100vh and the list
  // scrolls, so report the natural height (what the list hides added back), not the box.
  const heights = L.createHeightReporter(post);
  const sizeObserver = new ResizeObserver(function () {
    heights.report(els.popover.offsetHeight - els.list.clientHeight + els.list.scrollHeight);
  });
  sizeObserver.observe(els.popover);

  const debouncer = L.createTempDebouncer(function (ac, value) {
    // Fold the sent value into the host copy so the number does not snap back before the reply.
    const v = findView(ac);
    if (v && v.state.ok) v.state = { ok: L.applyCommand(v.state.ok, { set_temp: value }) };
    post(L.commandMessage(ac, { set_temp: value }));
  });

  function announce(text) {
    els.live.textContent = text;
  }

  function findView(id) {
    return hostViews && hostViews.find(function (v) { return v.id === id; });
  }

  // Optimistic update of the host copy for immediate (non-debounced) commands.
  function sendNow(id, cmd) {
    const v = findView(id);
    if (!v || !v.state.ok) return;
    delete errors[id];
    v.state = { ok: L.applyCommand(v.state.ok, cmd) };
    render();
    post(L.commandMessage(id, cmd));
  }

  function stepTemp(id, delta) {
    const v = displayed().find(function (x) { return x.id === id; });
    if (!v || !v.state.ok) return;
    const next = L.clampTemp(v.state.ok.temp_c + delta);
    if (next === v.state.ok.temp_c) return;
    delete errors[id];
    debouncer.push(id, next);
    render();
  }

  function displayed() {
    return hostViews ? L.overlayViews(hostViews, debouncer.pending()) : [];
  }

  function toggleOpen(id) {
    openId = openId === id ? null : id;
    render();
  }

  // ---------- Card construction (once per AC id) ----------

  function q(card, sel) {
    return card.querySelector(sel);
  }

  // Radio groups with a roving tabindex: arrows move the selection, Tab leaves the group.
  function wireRadioGroup(group, attr, onPick) {
    group.addEventListener('click', function (e) {
      const b = e.target.closest('[role="radio"]');
      if (b) onPick(b.getAttribute(attr));
    });
    group.addEventListener('keydown', function (e) {
      const keys = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1 };
      if (!(e.key in keys)) return;
      e.preventDefault();
      const radios = Array.from(group.querySelectorAll('[role="radio"]'));
      const i = radios.indexOf(document.activeElement);
      const next = radios[(i + keys[e.key] + radios.length) % radios.length];
      onPick(next.getAttribute(attr));
      next.focus();
    });
  }

  function createCard(id) {
    const card = els.tpl.content.firstElementChild.cloneNode(true);
    window.i18n.applyDom(card);
    const panelId = 'panel-' + id;
    q(card, '.panel').id = panelId;
    q(card, '.row-main').setAttribute('aria-controls', panelId);

    q(card, '.row-main').addEventListener('click', function () {
      if (card.dataset.variant === 'ok') toggleOpen(id);
    });
    q(card, '.switch').addEventListener('click', function () {
      const v = findView(id);
      if (v && v.state.ok) sendNow(id, { set_power: !v.state.ok.power });
    });
    card.querySelectorAll('.step-btn').forEach(function (b) {
      b.addEventListener('click', function () { stepTemp(id, Number(b.dataset.step)); });
    });
    q(card, '.temp').addEventListener('keydown', function (e) {
      const keys = { ArrowUp: 1, ArrowRight: 1, ArrowDown: -1, ArrowLeft: -1 };
      if (e.key in keys) {
        e.preventDefault();
        stepTemp(id, keys[e.key]);
      }
    });
    wireRadioGroup(q(card, '.modes'), 'data-mode', function (m) { sendNow(id, { set_mode: m }); });
    wireRadioGroup(q(card, '.segmented'), 'data-fan', function (f) { sendNow(id, { set_fan: f }); });
    q(card, '.notice-action').addEventListener('click', function () {
      if (card.dataset.action === 'settings') {
        post({ type: 'open_settings' });
      } else {
        delete errors[id];
        render();
        post({ type: 'get_state' });
      }
    });
    return card;
  }

  // ---------- Rendering (idempotent; only touches what changed) ----------

  function setText(el, text) {
    if (el.textContent !== text) el.textContent = text;
  }

  function renderCard(card, v) {
    const variant = L.rowVariant(v);
    const s = v.state.ok;
    const open = variant === 'ok' && openId === v.id;
    const inlineErr = errors[v.id];

    card.dataset.variant = variant;
    card.dataset.mode = s ? s.mode : '';
    card.classList.toggle('is-on', !!(s && s.power));
    card.classList.toggle('is-open', open);
    card.classList.toggle('has-error', !!inlineErr);

    const main = q(card, '.row-main');
    main.setAttribute('aria-expanded', String(open));
    main.disabled = variant !== 'ok';
    const panel = q(card, '.panel');
    panel.inert = !open;

    const name = q(card, '.row-name');
    setText(name, v.name);
    name.setAttribute('title', v.name); // user text may be ellipsized

    let sub = t('ac.kind.' + v.kind);
    if (variant === 'unreachable') sub = t('status.no_response');
    if (variant === 'setup') sub = t('status.setup_needed');
    setText(q(card, '.row-sub'), sub);
    q(card, '.row-sub').setAttribute('title', sub);

    const iconHref = variant === 'unreachable' ? '#i-offline'
      : variant === 'setup' ? '#i-settings'
      : variant === 'error' ? '#i-alert'
      : '#i-' + s.mode;
    q(card, '.mode-icon').setAttribute('href', iconHref);

    // Notice: row error (variant) or inline command error from onError.
    const err = inlineErr || v.state.err;
    const notice = q(card, '.notice');
    notice.hidden = !err;
    if (err) {
      const isSetup = err.code === 'setup_needed';
      card.dataset.action = isSetup ? 'settings' : 'retry';
      setText(q(card, '.notice-text'), t(L.errorKey(err)));
      const action = isSetup ? t('app.open_settings') : t('status.retry');
      setText(q(card, '.notice-action-label'), action);
      q(card, '.notice-action').setAttribute('title', action);
      q(card, '.notice-action-icon').setAttribute('href', isSetup ? '#i-settings' : '#i-retry');
    }

    if (!s) return;

    const temp = window.i18n.formatTemp(s.temp_c);
    setText(q(card, '.row-temp'), s.power ? temp : t('ac.power.off'));
    const sw = q(card, '.switch');
    sw.setAttribute('aria-checked', String(s.power));

    const valueEl = q(card, '.temp-value');
    const prev = shownTemp[v.id];
    if (prev !== undefined && prev !== s.temp_c) {
      valueEl.classList.remove('roll-up', 'roll-down');
      void valueEl.offsetWidth; // restart the animation: each click re-triggers it
      valueEl.classList.add(s.temp_c > prev ? 'roll-up' : 'roll-down');
    }
    shownTemp[v.id] = s.temp_c;
    setText(valueEl, temp);
    const spin = q(card, '.temp');
    spin.setAttribute('aria-valuenow', String(s.temp_c));
    spin.setAttribute('aria-valuetext', temp);
    // aria-disabled (not disabled) so keyboard focus stays on the button at the bound.
    q(card, '[data-step="-1"]').setAttribute('aria-disabled', String(s.temp_c <= L.MIN_TEMP));
    q(card, '[data-step="1"]').setAttribute('aria-disabled', String(s.temp_c >= L.MAX_TEMP));

    card.querySelectorAll('.mode').forEach(function (b) {
      const on = b.dataset.mode === s.mode;
      b.setAttribute('aria-checked', String(on));
      b.tabIndex = on ? 0 : -1;
    });
    const fans = ['auto', 'low', 'mid', 'high'];
    q(card, '.segmented').style.setProperty('--i', String(Math.max(0, fans.indexOf(s.fan))));
    card.querySelectorAll('.seg').forEach(function (b) {
      const on = b.dataset.fan === s.fan;
      b.setAttribute('aria-checked', String(on));
      b.tabIndex = on ? 0 : -1;
    });

    const irNote = q(card, '.ir-note');
    irNote.hidden = v.kind !== 'tuya_ir';
    const at = L.sentAt(s);
    const sentEl = q(card, '.ir-sent');
    sentEl.hidden = at === null;
    if (at !== null) setText(sentEl, t('status.sent_ago', { time: window.i18n.formatRelativeTime(at) }));
  }

  function render() {
    const loading = hostViews === null;
    els.skeleton.hidden = !loading;
    els.loading.hidden = !loading;
    els.list.setAttribute('aria-busy', String(loading));
    if (loading) return;

    const views = displayed();
    const seen = new Set();
    views.forEach(function (v, i) {
      seen.add(v.id);
      let card = cards.get(v.id);
      if (!card) {
        card = createCard(v.id);
        cards.set(v.id, card);
        sizeObserver.observe(card); // expanding a card inside a capped popover
      }
      // Keep host order without re-inserting nodes that are already in place.
      const at = els.list.children[i];
      if (at !== card) els.list.insertBefore(card, at || els.loading);
      renderCard(card, v);
    });
    cards.forEach(function (card, id) {
      if (!seen.has(id)) {
        sizeObserver.unobserve(card);
        card.remove();
        cards.delete(id);
      }
    });
    if (openId && !seen.has(openId)) openId = null;

    const ok = views.filter(function (v) { return v.state.ok; });
    const on = ok.filter(function (v) { return v.state.ok.power; }).length;
    setText(els.summary, ok.length ? t(on === 1 ? 'tray.tooltip_one' : 'tray.tooltip', { count: on, total: ok.length }) : '');
  }

  // ---------- Popover lifecycle ----------

  function playEntrance() {
    const p = els.popover;
    p.classList.remove('is-leaving');
    p.style.animation = 'none';
    void p.offsetWidth;
    p.style.animation = '';
  }

  function hide() {
    const p = els.popover;
    if (p.classList.contains('is-leaving')) return;
    p.classList.add('is-leaving');
    let done = false;
    const finish = function () {
      if (done) return;
      done = true;
      post({ type: 'hide' });
      // Never leave the content invisible if the host did not hide the window (or skips onShow).
      setTimeout(function () { p.classList.remove('is-leaving'); }, 600);
    };
    p.addEventListener('animationend', finish, { once: true });
    setTimeout(finish, 250); // animationend may never fire (hidden window, no animation)
  }

  document.addEventListener('keydown', function (e) {
    if (e.key === 'Escape') {
      e.preventDefault();
      hide();
    }
  });
  document.getElementById('settings').addEventListener('click', function () {
    post({ type: 'open_settings' });
  });

  // "sent 3 minutes ago" stays honest while the popover is open.
  setInterval(function () {
    if (hostViews) render();
  }, 30000);

  window.acbar = {
    onInit: function (payload) {
      const p = payload || {};
      window.i18n.init(p.locale, p.dict, p.fallbackDict);
      document.documentElement.lang = p.locale || 'en';
      window.i18n.applyDom(document);
      render();
    },
    onState: function (views) {
      hostViews = Array.isArray(views) ? views : [];
      confirmed = {};
      hostViews.forEach(function (v) { confirmed[v.id] = JSON.stringify(v); });
      render();
    },
    onError: function (acId, err) {
      errors[acId] = err || {};
      // The command was rejected: drop the optimistic edit and show the last host state again.
      const i = hostViews ? hostViews.findIndex(function (v) { return v.id === acId; }) : -1;
      if (i >= 0 && confirmed[acId]) hostViews[i] = JSON.parse(confirmed[acId]);
      render();
      announce(t(L.errorKey(err)));
    },
    // The host calls this each time it shows the window.
    onShow: function () {
      playEntrance();
      post({ type: 'get_state' });
    },
  };

  window.i18n.applyDom(document);
  render();
  post({ type: 'get_state' });
})();
