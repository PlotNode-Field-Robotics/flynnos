/* Appearance, applied before first paint (no flash of the wrong theme).
   This is a plain classic script loaded from <head> with src= (never inline:
   the CSP is script-src 'self'). It runs before the body exists, so the very
   first frame already has the saved theme, text size and motion setting.

   It only sets data-* attributes (data-theme, data-size, data-motion) on
   <html> and the browser-bar colour; all the looks are CSS (styles/themes.css
   and styles/tokens.css). Choices live in this browser only (localStorage,
   one key); nothing goes to the server.

   First visit: nothing is saved, so the device's own preferences give the
   starting point once (light scheme -> Daylight, reduced motion -> reduced),
   and that starting point is saved. After that the saved choice always wins
   and the device preference is not asked again.

   The lists below must match lib/appearance.svelte.ts; scripts/contrast-check.mjs
   fails CI when they drift apart. */
(function () {
  var KEY = 'flynnos.appearance';
  var THEMES = {
    'field-kit': '#0e1014',
    'amber-bbs': '#0c0803',
    'neon-tiling': '#090912',
    daylight: '#f6f3ec',
  };
  var LIGHT = { daylight: 1 };
  var SIZES = ['small', 'default', 'large', 'larger', 'largest'];
  var MOTIONS = ['full', 'reduced'];

  var saved;
  try {
    saved = JSON.parse(localStorage.getItem(KEY) || 'null');
  } catch {
    saved = null;
  }
  if (!saved || typeof saved !== 'object') saved = {};

  function asks(q) {
    try {
      return !!(window.matchMedia && window.matchMedia(q).matches);
    } catch {
      return false;
    }
  }

  var fresh = !saved.theme && !saved.size && !saved.motion;
  var theme = Object.prototype.hasOwnProperty.call(THEMES, saved.theme)
    ? saved.theme
    : asks('(prefers-color-scheme: light)')
      ? 'daylight'
      : 'field-kit';
  var size = SIZES.indexOf(saved.size) >= 0 ? saved.size : 'default';
  var motion =
    MOTIONS.indexOf(saved.motion) >= 0
      ? saved.motion
      : asks('(prefers-reduced-motion: reduce)')
        ? 'reduced'
        : 'full';

  var root = document.documentElement;
  root.setAttribute('data-theme', theme);
  root.setAttribute('data-size', size);
  root.setAttribute('data-motion', motion);

  var color = document.querySelector('meta[name="theme-color"]');
  if (color) color.setAttribute('content', THEMES[theme]);
  var scheme = document.querySelector('meta[name="color-scheme"]');
  if (scheme) scheme.setAttribute('content', LIGHT[theme] ? 'light' : 'dark');

  if (fresh) {
    try {
      localStorage.setItem(KEY, JSON.stringify({ v: 1, theme: theme, size: size, motion: motion }));
    } catch {
      /* storage off: the choice lasts this page only */
    }
  }
})();
