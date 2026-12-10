// Pure UI logic (no DOM), exposed as window.acbarLogic. Unit tested under Node.
(function () {
  const MIN_TEMP = 16;
  const MAX_TEMP = 30;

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

  const ERROR_CODES = ['unreachable', 'auth', 'remote', 'setup_needed', 'io'];
  function errorKey(err) {
    return err && ERROR_CODES.indexOf(err.code) >= 0 ? 'error.' + err.code : 'error.unknown';
  }

  window.acbarLogic = {
    MIN_TEMP: MIN_TEMP,
    MAX_TEMP: MAX_TEMP,
    clampTemp: clampTemp,
    commandMessage: commandMessage,
    createTempDebouncer: createTempDebouncer,
    createHeightReporter: createHeightReporter,
    overlayViews: overlayViews,
    applyCommand: applyCommand,
    sentAt: sentAt,
    rowVariant: rowVariant,
    errorKey: errorKey,
  };
})();
