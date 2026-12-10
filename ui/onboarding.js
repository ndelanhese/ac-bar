// First-run welcome (third view of the popover) and the "Start at login" row in Settings.
// Exposed as window.acbarOnboarding.create. Step logic is pure, in logic.js (onboardingReduce).
// Host -> JS (routed by app.js): onLoginItem({status, err}), onProbe({ok} | {err}).
// JS -> host: login_item_get, login_item_set, login_item_open_settings, local_network_probe,
// onboarding_complete.
(function () {
  const L = window.acbarLogic;

  const STEPS = {
    welcome: { icon: '#i-cool', title: 'onboarding.welcome.title', text: 'onboarding.welcome.body', note: 'onboarding.welcome.keychain' },
    login: { icon: '#i-power', title: 'onboarding.login.title', text: 'onboarding.login.body', note: null },
    network: { icon: '#i-network', title: 'onboarding.network.title', text: 'onboarding.network.body', note: 'onboarding.network.tuya_note' },
    setup: { icon: '#i-remote', title: 'onboarding.setup.title', text: 'onboarding.setup.body', note: null },
  };
  const PRIMARY = {
    start: 'onboarding.welcome.start',
    enable: 'onboarding.login.enable',
    continue: 'onboarding.continue',
    allow: 'onboarding.network.allow',
    retry: 'onboarding.network.retry',
    setup: 'onboarding.setup.start',
  };

  function create(opts) {
    const t = window.i18n.t;
    const post = opts.post;
    const $ = function (id) { return document.getElementById(id); };
    const els = {
      back: $('ob-back'), skip: $('ob-skip'), dots: $('ob-dots'), step: $('ob-step'),
      tile: $('ob-tile'), icon: $('ob-icon'), progress: $('ob-progress'), title: $('ob-title'),
      text: $('ob-text'), note: $('ob-note'), result: $('ob-result'), resultText: $('ob-result-text'),
      resultHint: $('ob-result-hint'), openLogin: $('ob-open-login'),
      secondary: $('ob-secondary'), secondaryLabel: $('ob-secondary-label'),
      primary: $('ob-primary'), primaryLabel: $('ob-primary-label'),
      // Settings row
      sw: $('login-switch'), swNote: $('login-note'), swOpen: $('login-open'),
    };

    let state = L.onboardingInit();
    let loginBusy = false;
    let loginWant = null; // the value the user just asked for (Settings switch), while busy
    let lastLogin = { status: null, err: null }; // what the system said last (Settings row)

    // error.detail.<token> when the locale has it, else the generic message for the code.
    function errorText(err) {
      const key = 'error.detail.' + (err && err.detail);
      const s = t(key);
      return s !== key ? s : t(L.errorKey(err));
    }

    function needsLoginItemsLink(status, err) {
      return status === 'requires_approval' || !!(err && err.detail === 'login_item_denied');
    }

    function setBusy(btn, on) {
      btn.classList.toggle('is-busy', on);
      btn.setAttribute('aria-busy', String(on));
      btn.setAttribute('aria-disabled', String(on));
    }

    // ---------- Onboarding view ----------

    function renderResult() {
      let text = '';
      let hint = '';
      let kind = '';
      let link = false;
      if (state.step === 'login') {
        const key = L.loginNote(state.login, state.loginErr);
        if (key) text = t(key);
        kind = state.loginErr ? 'error' : state.login === 'enabled' ? 'ok' : state.login === 'requires_approval' ? 'warn' : '';
        link = needsLoginItemsLink(state.login, state.loginErr);
      } else if (state.step === 'network') {
        if (state.probe === 'busy') text = t('onboarding.network.checking');
        if (state.probe === 'asked') text = t('onboarding.network.asked');
        if (state.probe === 'failed') {
          const err = state.probeErr || {};
          text = errorText(err);
          const h = L.hintKey(err, 'midea');
          // The LAN hints already name the Local Network setting; otherwise say where it is.
          hint = h ? t(h) : t('onboarding.network.denied');
          kind = 'error';
        }
      }
      els.resultText.textContent = text;
      els.resultHint.textContent = hint;
      els.resultHint.hidden = !hint;
      els.openLogin.hidden = !link;
      // The live region itself always stays in the tree (only its text changes), so screen
      // readers announce each new result; CSS hides it while empty.
      els.result.dataset.kind = kind;
      els.result.classList.toggle('is-empty', !text);
    }

    function render() {
      const step = STEPS[state.step];
      const p = L.onboardingProgress(state);
      els.dots.querySelectorAll('li').forEach(function (li, i) {
        li.classList.toggle('is-done', i < p.step - 1);
        li.classList.toggle('is-current', i === p.step - 1);
      });
      els.progress.textContent = t('onboarding.progress', { step: p.step, total: p.total });
      els.back.hidden = state.step === 'welcome';
      els.skip.hidden = state.step === 'setup';
      els.tile.dataset.step = state.step;
      els.icon.setAttribute('href', step.icon);
      els.title.textContent = t(step.title);
      els.text.textContent = t(step.text);
      els.note.hidden = !step.note;
      els.note.textContent = step.note ? t(step.note) : '';

      const primary = L.onboardingPrimary(state);
      els.primaryLabel.textContent = t(PRIMARY[primary]);
      setBusy(els.primary, (primary === 'enable' && loginBusy) || state.probe === 'busy' && state.step === 'network');
      // Secondary: "Not now" on the permission steps (only while not granted), "Later" at the end.
      let secondary = null;
      if (state.step === 'login' && primary === 'enable') secondary = 'onboarding.login.not_now';
      if (state.step === 'network' && primary !== 'continue') secondary = 'onboarding.login.not_now';
      if (state.step === 'setup') secondary = 'onboarding.setup.later';
      els.secondary.hidden = !secondary;
      els.secondaryLabel.textContent = secondary ? t(secondary) : '';
      renderResult();
      opts.measure();
    }

    function animateStep(dir) {
      const s = els.step;
      s.classList.remove('enter-fwd', 'enter-back');
      void s.offsetWidth;
      s.classList.add(dir > 0 ? 'enter-fwd' : 'enter-back');
    }

    function dispatch(ev) {
      const before = state;
      state = L.onboardingReduce(state, ev);
      if (state === before) return;
      if (state.done) {
        post({ type: 'onboarding_complete' });
        opts.onExit(state.exit);
        return;
      }
      if (state.step !== before.step) {
        animateStep(ev.type === 'back' ? -1 : 1);
        render();
        els.title.focus();
        return;
      }
      render();
    }

    function onPrimary() {
      if (els.primary.getAttribute('aria-disabled') === 'true') return;
      const action = L.onboardingPrimary(state);
      if (action === 'enable') {
        loginBusy = true;
        render();
        post({ type: 'login_item_set', enabled: true });
      } else if (action === 'allow' || action === 'retry') {
        dispatch({ type: 'probe_start' });
        post({ type: 'local_network_probe' });
      } else if (action === 'setup') {
        dispatch({ type: 'finish', setup: true });
      } else {
        dispatch({ type: 'next' });
      }
    }

    function onSecondary() {
      if (state.step === 'login') dispatch({ type: 'not_now' });
      else if (state.step === 'setup') dispatch({ type: 'finish', setup: false });
      else dispatch({ type: 'next' });
    }

    // ---------- Settings row (real state, re-read on every open) ----------

    function renderSwitch() {
      const s = lastLogin.status;
      const view = L.loginSwitch(s, lastLogin.err, loginBusy, loginWant);
      els.sw.setAttribute('aria-checked', String(view.on));
      els.sw.setAttribute('aria-disabled', String(view.disabled));
      const key = L.loginNote(s, lastLogin.err);
      els.swNote.hidden = !key;
      els.swNote.textContent = key ? t(key) : '';
      els.swNote.classList.toggle('is-error', !!lastLogin.err);
      els.swOpen.hidden = !needsLoginItemsLink(s, lastLogin.err);
    }

    els.sw.addEventListener('click', function () {
      if (els.sw.getAttribute('aria-disabled') === 'true') return;
      loginBusy = true;
      loginWant = els.sw.getAttribute('aria-checked') !== 'true';
      renderSwitch(); // optimistic; the reply has the truth
      post({ type: 'login_item_set', enabled: loginWant });
    });
    [els.swOpen, els.openLogin].forEach(function (b) {
      b.addEventListener('click', function () { post({ type: 'login_item_open_settings' }); });
    });
    els.primary.addEventListener('click', onPrimary);
    els.secondary.addEventListener('click', onSecondary);
    els.back.addEventListener('click', function () { dispatch({ type: 'back' }); });
    els.skip.addEventListener('click', function () { dispatch({ type: 'skip' }); });

    return {
      // Shows step 1 again (first run, or "Run welcome again" in Settings).
      start: function () {
        state = L.onboardingInit();
        loginBusy = false;
        loginWant = null;
        render();
        post({ type: 'login_item_get' });
      },
      focus: function () { els.title.focus(); },
      // Settings opened: ask the system again (the user may have changed it there).
      refreshLogin: function () {
        loginBusy = true; // reading; the reply re-enables the switch
        loginWant = null;
        renderSwitch();
        post({ type: 'login_item_get' });
      },
      onLoginItem: function (r) {
        const v = r || {};
        loginBusy = false;
        loginWant = null;
        lastLogin = { status: v.status || null, err: v.err || null };
        renderSwitch();
        state = L.onboardingReduce(state, { type: 'login_result', status: v.status, err: v.err });
        render();
      },
      onProbe: function (r) { dispatch({ type: 'probe_result', result: r }); },
      relabel: function () { render(); renderSwitch(); },
    };
  }

  window.acbarOnboarding = { create: create };
})();
