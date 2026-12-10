// Tiny i18n helper, exposed as window.i18n. No build step, no modules.
// Strings come from locales/<tag>.json (loaded by the host and passed to init()).
(function () {
  let tag = 'en';
  let dict = {};
  let fallback = {};

  function init(localeTag, d, fb) {
    tag = localeTag || 'en';
    dict = d || {};
    fallback = fb || {};
  }

  // dict -> fallback -> key; replaces {name} placeholders.
  function t(key, params) {
    let s = key in dict ? dict[key] : key in fallback ? fallback[key] : key;
    // Single pass over the template: substituted values are never re-scanned.
    if (params) {
      s = s.replace(/\{([^{}]*)\}/g, function (m, name) {
        return Object.prototype.hasOwnProperty.call(params, name) ? String(params[name]) : m;
      });
    }
    return s;
  }

  // Invalid (non-number / non-finite) input returns '' rather than throwing or showing 'NaN'.
  function formatTemp(n) {
    if (typeof n !== 'number' || !Number.isFinite(n)) return '';
    return new Intl.NumberFormat(tag, { maximumFractionDigits: 0 }).format(n) + '°';
  }

  const UNITS = [
    ['day', 86400],
    ['hour', 3600],
    ['minute', 60],
  ];

  function formatRelativeTime(unixSeconds) {
    if (typeof unixSeconds !== 'number' || !Number.isFinite(unixSeconds)) return '';
    const diff = Math.round(unixSeconds - Date.now() / 1000); // negative = past
    const abs = Math.abs(diff);
    // Under 45 s, and future timestamps (clock skew), read as "just now".
    if (diff > 0 || abs < 45) return t('status.just_now');
    const rtf = new Intl.RelativeTimeFormat(tag, { numeric: 'auto' });
    for (const [unit, secs] of UNITS) {
      if (abs >= secs) return rtf.format(Math.round(diff / secs), unit);
    }
    return rtf.format(Math.round(diff / 60), 'minute');
  }

  // Fills data-i18n (text) and data-i18n-{aria-label,title,placeholder} (attributes).
  function applyDom(root) {
    root.querySelectorAll('[data-i18n]').forEach(function (el) {
      el.textContent = t(el.getAttribute('data-i18n'));
    });
    ['aria-label', 'title', 'placeholder'].forEach(function (attr) {
      root.querySelectorAll('[data-i18n-' + attr + ']').forEach(function (el) {
        el.setAttribute(attr, t(el.getAttribute('data-i18n-' + attr)));
      });
    });
  }

  window.i18n = { init: init, t: t, formatTemp: formatTemp, formatRelativeTime: formatRelativeTime, applyDom: applyDom };
})();
