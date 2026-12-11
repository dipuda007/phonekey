// PhoneKey 32: the Aim tab (crosshair designer, phone cursor) and the mouse-rate card of the Camera tab.
// The previews draw the same shapes, in the same proportions, as the phone overlay (server CursorOverlay):
// what you set here is what the phone shows.
import { h, ic, btn, toggle, seg, slider, row, card, round } from './ui.js';

export const CROSSHAIR_SHAPES = [
  ['dot', 'Dot'], ['cross', 'Cross'], ['cross_dot', 'Cross + dot'],
  ['circle', 'Circle'], ['circle_dot', 'Circle + dot'], ['t', 'T'],
  ['x', 'X'], ['chevron', 'Chevron'], ['cross_circle', 'Scope'],
];
export const CURSOR_STYLES = [['arrow', 'Arrow'], ['dot', 'Dot'], ['ring', 'Ring']];
const CROSSHAIR_COLORS = ['#07ff18', '#22d3ee', '#ffe600', '#ff3b3b', '#ff2bd6', '#ff8a00', '#ffffff'];
const CURSOR_COLORS = ['#ffd21f', '#22d3ee', '#ffffff', '#07ff18', '#ff2bd6', '#ff3b3b'];
const ARROW = [[0, 0], [0, 17], [4, 13.5], [7, 20], [9.8, 18.8], [7, 12.4], [12.2, 12.4]];
const HAS_GAP = new Set(['cross', 'cross_dot', 't', 'x', 'cross_circle']);
const DEFAULTS = {
  crosshair: 'look', crosshair_style: 'dot', crosshair_size: 14, crosshair_thickness: 2, crosshair_gap: 4,
  crosshair_outline: true, crosshair_opacity: 100, crosshair_color: '#07ff18',
};

const num = (v, d) => (Number.isFinite(Number(v)) ? Number(v) : d);
const hex = (v, d) => (/^#[0-9a-f]{6}$/i.test(String(v || '')) ? String(v).toLowerCase() : d);

/** The crosshair settings, read with their defaults and limits. */
export function crosshairOf(s) {
  const style = CROSSHAIR_SHAPES.some(x => x[0] === s.crosshair_style) ? s.crosshair_style : 'dot';
  return {
    mode: ['off', 'look', 'always'].includes(s.crosshair) ? s.crosshair : 'look',
    style,
    size: Math.min(64, Math.max(4, num(s.crosshair_size, 14))),
    thickness: Math.min(12, Math.max(1, num(s.crosshair_thickness, 2))),
    gap: Math.min(30, Math.max(0, num(s.crosshair_gap, 4))),
    outline: s.crosshair_outline !== false,
    opacity: Math.min(100, Math.max(10, num(s.crosshair_opacity, 100))),
    color: hex(s.crosshair_color, '#07ff18'),
  };
}

/** SVG markup of a crosshair `c` (crosshairOf) drawn `k` times its phone size, centred in a `box` px square. */
export function crosshairSvg(c, box, k = 1) {
  const m = box / 2;
  const r = (c.size / 2) * k;
  const t = c.thickness * k;
  const g = Math.min(c.gap * k, r * 0.8);
  const dot = Math.max(1, t * 0.9);
  const o = c.outline ? Math.max(1, 1.6 * k) : 0;
  const pass = (color, grow) => {
    const sw = t + 2 * grow;
    const L = (x0, y0, x1, y1, cap = 'butt') => {
      // made `grow` longer at both ends, like the phone's outline pass
      const len = Math.hypot(x1 - x0, y1 - y0) || 1;
      const ux = ((x1 - x0) / len) * grow;
      const uy = ((y1 - y0) / len) * grow;
      return `<line x1="${x0 - ux}" y1="${y0 - uy}" x2="${x1 + ux}" y2="${y1 + uy}" stroke="${color}" stroke-width="${sw}" stroke-linecap="${cap}"/>`;
    };
    const arms = (from, to, top = true) => {
      if (to <= from) to = from + 1;
      return L(m + from, m, m + to, m) + L(m - from, m, m - to, m) + L(m, m + from, m, m + to) + (top ? L(m, m - from, m, m - to) : '');
    };
    const ring = rr => `<circle cx="${m}" cy="${m}" r="${Math.max(1, rr)}" fill="none" stroke="${color}" stroke-width="${sw}"/>`;
    const disc = rr => `<circle cx="${m}" cy="${m}" r="${rr}" fill="${color}"/>`;
    const q = 0.7071;
    switch (c.style) {
      case 'cross': return arms(g, r);
      case 'cross_dot': return arms(g, r) + disc(dot + grow);
      case 'circle': return ring(r - t / 2);
      case 'circle_dot': return ring(r - t / 2) + disc(dot + grow);
      case 't': return arms(g, r, false);
      case 'x': return L(m + g * q, m + g * q, m + r * q, m + r * q) + L(m - g * q, m + g * q, m - r * q, m + r * q)
        + L(m + g * q, m - g * q, m + r * q, m - r * q) + L(m - g * q, m - g * q, m - r * q, m - r * q);
      case 'chevron': return L(m, m, m - r * q, m + r * q, 'round') + L(m, m, m + r * q, m + r * q, 'round');
      case 'cross_circle': return ring(r - t / 2) + arms(g, r * 0.62);
      default: return disc(r + grow);
    }
  };
  const a = c.opacity / 100;
  return `<svg viewBox="0 0 ${box} ${box}" width="${box}" height="${box}" aria-hidden="true">`
    + (o ? `<g opacity="${(0.69 * a).toFixed(3)}">${pass('#000', o)}</g>` : '')
    + `<g opacity="${a.toFixed(3)}">${pass(c.color, 0)}</g></svg>`;
}

/** SVG markup of the phone cursor (`style`, `color`, `scale` percent) in a `box` px square. */
export function cursorSvg(style, color, scale, box) {
  const k = Math.min(2.5, Math.max(0.5, scale / 100)) * 1.35;
  const sw = 1.3 * Math.max(0.8, k);
  if (style === 'dot' || style === 'ring') {
    const m = box / 2;
    const rr = (style === 'dot' ? 4.5 : 7) * k;
    if (style === 'dot') return `<svg viewBox="0 0 ${box} ${box}" width="${box}" height="${box}" aria-hidden="true"><circle cx="${m}" cy="${m}" r="${rr}" fill="${color}" stroke="#1a1a1a" stroke-width="${sw}"/></svg>`;
    const w = Math.max(2, rr * 0.32);
    const dr = Math.max(1.5, rr * 0.18);
    return `<svg viewBox="0 0 ${box} ${box}" width="${box}" height="${box}" aria-hidden="true">`
      + `<circle cx="${m}" cy="${m}" r="${rr - w / 2}" fill="none" stroke="#1a1a1a" stroke-width="${w + 2 * sw}"/>`
      + `<circle cx="${m}" cy="${m}" r="${rr - w / 2}" fill="none" stroke="${color}" stroke-width="${w}"/>`
      + `<circle cx="${m}" cy="${m}" r="${dr + sw * 0.6}" fill="#1a1a1a"/><circle cx="${m}" cy="${m}" r="${dr}" fill="${color}"/></svg>`;
  }
  const s = 0.85 * k;
  const ox = box / 2 - 6 * s;
  const oy = box / 2 - 10 * s;
  const pts = ARROW.map(([x, y]) => `${(ox + x * s).toFixed(2)},${(oy + y * s).toFixed(2)}`).join(' ');
  return `<svg viewBox="0 0 ${box} ${box}" width="${box}" height="${box}" aria-hidden="true"><polygon points="${pts}" fill="${color}" stroke="#1a1a1a" stroke-width="${sw}" stroke-linejoin="round"/></svg>`;
}

/** The colour row: preset swatches and a custom colour picker. */
function colorRow(label, colors, current, onPick) {
  const pick = h('input', { type: 'color', value: current, class: 'swatch-pick', 'aria-label': `${label}: any colour`, title: 'Any colour' });
  const wrap = h('div', { class: 'swatches' });
  const mark = v => { for (const b of wrap.querySelectorAll('.swatch')) b.classList.toggle('on', b.dataset.c === v); pick.classList.toggle('on', !colors.includes(v)); };
  for (const c of colors) {
    const b = h('button', { class: 'swatch', type: 'button', 'data-c': c, style: { background: c }, 'aria-label': c, title: c });
    b.addEventListener('click', () => { pick.value = c; mark(c); onPick(c, true); });
    wrap.append(b);
  }
  pick.addEventListener('input', () => { mark(pick.value.toLowerCase()); onPick(pick.value.toLowerCase(), false); });
  pick.addEventListener('change', () => onPick(pick.value.toLowerCase(), true));
  wrap.append(pick);
  mark(current);
  return h('div', { class: 'stack' }, row(label, null), wrap);
}

/** Calls `f` at most every `ms` while values keep coming, and once more with the last one. */
function throttle(f, ms = 70) {
  let last = 0;
  let timer = 0;
  let args = null;
  return (...a) => {
    args = a;
    const now = performance.now();
    clearTimeout(timer);
    if (now - last >= ms) { last = now; f(...args); } else timer = setTimeout(() => { last = performance.now(); f(...args); }, ms);
  };
}

export function aimSig(S) {
  const s = S.settings;
  return ['crosshair', 'crosshair_style', 'crosshair_size', 'crosshair_thickness', 'crosshair_gap', 'crosshair_outline', 'crosshair_opacity', 'crosshair_color',
    'phone_cursor', 'cursor_style', 'cursor_color', 'cursor_scale', 'cursor_speed'].map(k => JSON.stringify(s[k])).join('|') + `|${S.shotN}|${S.state?.link?.state}`;
}

export function aimTab({ S, setSetting, rerender }) {
  const s = S.settings;
  const c = crosshairOf(s);
  // ---- crosshair
  const stage = h('div', { class: 'aim-stage' });
  if (S.shotN > 0) stage.style.backgroundImage = `url(shot.png?n=${S.shotN})`;
  const art = h('div', { class: 'aim-art' });
  stage.append(art, h('span', { class: 'aim-tag' }, ic('phone', 12), 'Preview at 2×'));
  const draw = () => { art.innerHTML = crosshairSvg(c, 168, 2); stage.classList.toggle('off', c.mode === 'off'); };
  draw();
  const send = throttle((k, v) => setSetting(k, v));
  const live = (key, prop, v, fmt = x => x) => { c[prop] = v; draw(); send(key, fmt(v)); };

  const shapes = h('div', { class: 'shape-grid', role: 'radiogroup', 'aria-label': 'Crosshair shape' });
  for (const [id, label] of CROSSHAIR_SHAPES) {
    const b = h('button', { class: 'shape', type: 'button', 'aria-pressed': String(id === c.style), title: label, html: crosshairSvg({ ...c, style: id, size: 22, thickness: 2, gap: 3, opacity: 100, color: '#e9eef7', outline: false }, 34, 1) });
    b.append(h('span', null, label));
    b.addEventListener('click', () => { c.style = id; setSetting('crosshair_style', id); rerender(); });
    shapes.append(b);
  }
  const gapOk = HAS_GAP.has(c.style);
  const xh = card('Crosshair', 'target',
    stage,
    h('div', { class: 'stack' }, row('Show it', null, 'A crosshair in the middle of the phone screen. Not touchable: it never blocks a tap'),
      seg([['off', 'Off'], ['look', 'While aiming'], ['always', 'Always']], c.mode, v => { c.mode = v; draw(); setSetting('crosshair', v); })),
    h('div', { class: 'section-label' }, 'Shape'),
    shapes,
    colorRow('Colour', CROSSHAIR_COLORS, c.color, (v, commit) => { c.color = v; draw(); if (commit) setSetting('crosshair_color', v); else send('crosshair_color', v); }),
    row('Size', null, 'Across, in phone pixels'),
    slider({ value: c.size, min: 4, max: 64, step: 1, digits: 0, unit: ' px', onInput: v => live('crosshair_size', 'size', v, Math.round), onChange: v => setSetting('crosshair_size', Math.round(v)) }),
    c.style !== 'dot' ? [row('Thickness', null), slider({ value: c.thickness, min: 1, max: 12, step: 1, digits: 0, unit: ' px', onInput: v => live('crosshair_thickness', 'thickness', v, Math.round), onChange: v => setSetting('crosshair_thickness', Math.round(v)) })] : null,
    gapOk ? [row('Centre gap', null, 'Room left open in the middle'), slider({ value: c.gap, min: 0, max: 30, step: 1, digits: 0, unit: ' px', onInput: v => live('crosshair_gap', 'gap', v, Math.round), onChange: v => setSetting('crosshair_gap', Math.round(v)) })] : null,
    row('Opacity', null),
    slider({ value: c.opacity, min: 10, max: 100, step: 1, digits: 0, unit: '%', onInput: v => live('crosshair_opacity', 'opacity', v, Math.round), onChange: v => setSetting('crosshair_opacity', Math.round(v)) }),
    row('Dark outline', toggle(c.outline, v => { c.outline = v; draw(); setSetting('crosshair_outline', v); }), 'Keeps it readable on bright and dark scenes'),
    h('div', { class: 'btnrow' }, btn('Reset the crosshair', { icon: 'undo', sm: true, kind: 'ghost', onClick: () => { for (const [k, v] of Object.entries(DEFAULTS)) setSetting(k, v); rerender(); } })));

  // ---- phone cursor
  const cur = {
    on: s.phone_cursor !== false,
    style: CURSOR_STYLES.some(x => x[0] === s.cursor_style) ? s.cursor_style : 'arrow',
    color: hex(s.cursor_color, '#ffd21f'),
    scale: Math.min(250, Math.max(50, num(s.cursor_scale, 100))),
  };
  const cstage = h('div', { class: 'cursor-stage' });
  const cdraw = () => { cstage.innerHTML = cursorSvg(cur.style, cur.color, cur.scale, 96); cstage.classList.toggle('off', !cur.on); };
  cdraw();
  const styles = h('div', { class: 'seg full', role: 'radiogroup' });
  for (const [id, label] of CURSOR_STYLES) {
    const b = h('button', { type: 'button', 'aria-pressed': String(id === cur.style), html: cursorSvg(id, cur.color, 70, 22) });
    b.append(label);
    b.addEventListener('click', () => { for (const x of styles.children) x.setAttribute('aria-pressed', 'false'); b.setAttribute('aria-pressed', 'true'); cur.style = id; cdraw(); setSetting('cursor_style', id); });
    styles.append(b);
  }
  const cc = card('Phone cursor', 'mouse',
    row('Show the cursor on the phone', toggle(cur.on, v => { cur.on = v; cdraw(); setSetting('phone_cursor', v); }),
      'When mouse look is off, your mouse moves this cursor on the phone and a click taps where it points. Off: clicks still tap, the phone just shows no cursor'),
    h('div', { class: 'cursor-row' }, cstage,
      h('div', { class: 'grow stack' }, h('div', { class: 'section-label' }, 'Style'), styles)),
    colorRow('Colour', CURSOR_COLORS, cur.color, (v, commit) => { cur.color = v; cdraw(); if (commit) setSetting('cursor_color', v); else send('cursor_color', v); }),
    row('Size', null),
    slider({ value: cur.scale, min: 50, max: 250, step: 5, digits: 0, unit: '%', onInput: v => { cur.scale = v; cdraw(); send('cursor_scale', Math.round(v)); }, onChange: v => setSetting('cursor_scale', Math.round(v)) }),
    row('Cursor speed', null, 'Phone pixels per mouse count'),
    slider({ value: num(s.cursor_speed, 1.4), min: 0.3, max: 4, step: 0.1, digits: 1, unit: '×', onChange: v => setSetting('cursor_speed', round(v, 2)) }));
  return h('div', { class: 'fade-in stack' }, xh, cc);
}

// ---- mouse rate (Camera tab)
const RATES = [250, 500, 1000, 2000, 4000, 8000];

export function mouseSig(S) {
  return `${S.settings.look_rate_hz}|${S.settings.mouse_hz_max}|${S.settings.mouse_input}`;
}

/** The live part of the mouse card: the rate the mouse reports now. */
export function mouseNow(S) {
  const hz = S.state?.mouse?.hz;
  return hz ? `${Math.round(hz)} Hz` : 'move the mouse';
}

export function mouseCard({ S, setSetting, live }) {
  const max = num(S.settings.mouse_hz_max, 0);
  const want = num(S.settings.look_rate_hz, 500);
  const offered = RATES.filter(r => r <= 1000 || r <= max);
  const value = want <= 0 ? 0 : offered.includes(want) ? want : offered.reduce((a, b) => (Math.abs(b - want) < Math.abs(a - want) ? b : a), 500);
  const opts = offered.map(r => [r, r >= 1000 ? `${r / 1000}K` : String(r)]);
  opts.push([0, 'Max']);
  const tip = value === 0
    ? `Every report of your mouse goes to the phone as it comes${max ? ` (${max} Hz)` : ''}. The smoothest; the most USB traffic.`
    : max && value > max
      ? `Your mouse reports ${max} times a second, so the camera moves at most ${max} times a second: pick ${max} or Max.`
      : `The camera finger moves up to ${value} times a second. Higher is smoother.`;
  return card('Mouse rate', 'gauge',
    h('div', { class: 'kv' },
      h('div', null, 'Your mouse now'), h('div', null, live('mouseHz')),
      h('div', null, 'Fastest seen'), h('div', null, max ? `${max} Hz` : 'not yet')),
    h('div', { class: 'stack' }, row('Camera updates per second', null, 'From 250 up to the fastest your mouse reports'),
      seg(opts, value, v => setSetting('look_rate_hz', v), 'full small')),
    h('div', { class: 'note' }, tip),
    max && max < 500 ? h('div', { class: 'callout info' }, ic('info', 15), h('div', null, `Your mouse is set to ${max} Hz. Most gaming mice go to 1000 Hz or more in their own software ("report rate" or "polling rate"): turns get smoother.`)) : null);
}
