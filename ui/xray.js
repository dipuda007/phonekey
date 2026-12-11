// PhoneKey 32: the Latency X-ray panel (v28/PLAN.md F2; the app pushes {"t":"xray", ...} at 2 Hz).
// The panel is built once per shape (the list of stages) and then patched in place: the bars glide instead of the
// whole tab blinking twice a second, and a tip button never vanishes under the mouse in the middle of a click.
import { h, ic, btn } from './ui.js';

// Where each stage sits on the chain. Hues in fixed chain order, checked with the dataviz palette validator on the
// card surface #171a21 (2026-11-28: every neighbouring pair passes the colour-blind and the normal-vision gates).
// Green, amber and red stay reserved for status (good / warn / bad).
export const GROUPS = {
  pc: ['PC', '#338ced'],
  usb: ['USB', '#00a888'],
  phone: ['Phone', '#e76624'],
  game: ['Game', '#9887ef'],
  screen: ['Screen', '#e24d8b'],
  other: ['Other', '#6c7485'],
};
const STAGE_GROUP = { input: 'pc', pc: 'pc', slot: 'pc', usb: 'usb', buffer: 'phone', deliver: 'phone', wait: 'game', frame: 'game', queue: 'screen', scan: 'screen' };
const groupOf = id => STAGE_GROUP[id] || 'other';
const colorOf = id => GROUPS[groupOf(id)][1];

const num = v => typeof v === 'number' && Number.isFinite(v);
const set = (el, text) => { if (el.textContent !== text) el.textContent = text; };
const tinted = (el, color) => { el.style.setProperty('--c', color); return el; };

/** Milliseconds the way the panel prints them: 0.65, 1.3, 16.7, 120. */
export function ms(v) {
  if (!num(v)) return '--';
  if (v < 1) return String(Math.round(v * 100) / 100);
  if (v < 100) return v.toFixed(1);
  return String(Math.round(v));
}

/** The stages of a message, cleaned: unknown kinds count as estimated (the honest default). */
function stagesOf(x) {
  const list = Array.isArray(x?.stages) ? x.stages : [];
  return list.filter(s => s && typeof s === 'object').map(s => ({
    id: String(s.id ?? ''),
    label: String(s.label ?? s.id ?? ''),
    ms: num(s.ms) ? Math.max(0, s.ms) : 0,
    p95: num(s.p95) ? s.p95 : null,
    est: s.kind !== 'meas',
    hint: typeof s.hint === 'string' ? s.hint : '',
  }));
}
const totalOf = (x, st) => (num(x?.total) ? x.total : st.reduce((a, s) => a + s.ms, 0));

/** What makes the panel rebuild (everything else is patched in place). */
export function xraySig(x, connected) {
  if (!connected) return 'off';
  if (!x) return 'wait';
  if (x.ok === false) return `no|${x.why || ''}`;
  return `ok|${stagesOf(x).map(s => `${s.id}/${s.est ? 'e' : 'm'}/${s.label}`).join(',')}`;
}

/**
 * The X-ray panel. ctx: { S, ipc, setSetting, connected, toast }. Returns an element whose xrUpdate(x) patches the
 * numbers of a new message of the same shape.
 */
export function xrayPanel(ctx) {
  const x = ctx.S.xray;
  if (!ctx.connected) return emptyPanel(null);
  if (!x) return emptyPanel('wait');
  if (x.ok === false) return emptyPanel(x.why || '');
  const st0 = stagesOf(x);
  const patches = [];
  const root = h('div', { class: 'xr stack' },
    heroCard(ctx, st0, patches),
    worstSlot(ctx, patches),
    chainCard(st0, patches),
    tilesGrid(ctx, patches),
    cameraCard(patches));
  root.xrUpdate = nx => {
    if (!nx || nx.ok === false) return;
    for (const p of patches) {
      try { p(nx); } catch (e) { ctx.ipc('log', { text: `xray patch: ${e && e.stack || e}` }); }
    }
  };
  root.xrUpdate(x);
  return root;
}

// ---------------------------------------------------------------- not connected / waiting

function emptyPanel(why) {
  const waiting = why === 'wait';
  // a quiet sketch of the waterfall: where the numbers will be
  const ghost = h('div', { class: 'xr-ghost', 'aria-hidden': 'true' },
    [[0, 6], [6, 5], [11, 7], [18, 30], [48, 28], [76, 20]].map(([a, w]) => h('div', { class: 'xr-ghost-row' },
      h('i', { style: { width: `${18 + ((a * 7) % 30)}%` } }),
      h('div', { class: 'xr-track' }, h('b', { style: { left: `${a}%`, width: `${w}%` } })))));
  const el = h('div', { class: 'card xr-empty' },
    h('div', { class: 'xr-empty-ic' }, waiting ? h('div', { class: 'spinner' }) : ic('gantt', 22)),
    h('h3', null, waiting ? 'Measuring…' : 'Latency X-ray'),
    h('p', null, waiting
      ? 'The first numbers arrive within a second or two of connecting.'
      : 'Connect the phone to see every millisecond between your mouse and the phone’s screen: what PhoneKey measures, what it estimates, and the biggest delay right now.'),
    ghost,
    why && !waiting ? h('div', { class: 'note' }, why) : null);
  el.xrUpdate = () => {};
  return el;
}

// ---------------------------------------------------------------- hero: total, 60 s sparkline, the whole chain as one bar

function heroCard(ctx, st0, patches) {
  const total = h('span', { class: 'xr-total-n' });
  const split = h('div', { class: 'xr-split' });
  patches.push(x => {
    const st = stagesOf(x);
    const t = totalOf(x, st);
    set(total, num(t) ? String(Math.round(t)) : '--');
    const meas = st.filter(s => !s.est).reduce((a, s) => a + s.ms, 0);
    const est = st.filter(s => s.est).reduce((a, s) => a + s.ms, 0);
    set(split, `${ms(meas)} ms measured · ${ms(est)} ms estimated`);
  });
  const demo = ctx.S.state?.link?.demo;
  const head = h('div', { class: 'xr-eyebrow-row' },
    h('span', { class: 'xr-eyebrow' }, 'Mouse to screen'),
    h('span', { class: 'xr-live' }, h('i'), demo ? 'demo' : 'live'));
  const top = h('div', { class: 'xr-hero-top' },
    h('div', { class: 'xr-hero-l' }, head,
      h('div', { class: 'xr-total' }, h('span', { class: 'xr-approx' }, '≈'), total, h('span', { class: 'xr-total-u' }, 'ms')),
      split),
    sparkline(patches));

  // one whole split into its parts; a part too narrow for its number prints none (the rows below carry them all)
  const bar = h('div', { class: 'xr-bar', role: 'img' });
  const segs = st0.map(s => {
    const lab = h('span', { class: 'xr-bseg-l' });
    const seg = tinted(h('div', { class: `xr-bseg ${s.est ? 'est' : ''}` }, lab), colorOf(s.id));
    bar.append(seg);
    return { seg, lab };
  });
  patches.push(x => {
    const st = stagesOf(x);
    const t = Math.max(0.001, st.reduce((a, s) => a + s.ms, 0));
    const W = bar.clientWidth || 330;
    st.forEach((s, i) => {
      const it = segs[i];
      if (!it) return;
      it.seg.style.flexGrow = String(Math.max(s.ms, 0.0001));
      it.seg.dataset.tip = `${s.label}: ${ms(s.ms)} ms${s.est ? ' (estimated)' : ''}`;
      set(it.lab, (s.ms / t) * W >= 30 ? String(Math.round(s.ms)) : '');
    });
    bar.setAttribute('aria-label', st.map(s => `${s.label} ${ms(s.ms)} ms`).join(', '));
  });
  const used = [...new Set(st0.map(s => groupOf(s.id)))];
  const legend = h('div', { class: 'xr-legend' },
    used.map(g => h('span', null, tinted(h('i', { class: 'xr-sw' }), GROUPS[g][1]), GROUPS[g][0])),
    h('span', { class: 'xr-legend-est' }, h('i', { class: 'xr-sw est neutral' }), 'estimated'));
  return h('div', { class: 'card xr-hero' }, top, bar, legend);
}

const SVGNS = 'http://www.w3.org/2000/svg';
function svg(tag, attrs) {
  const e = document.createElementNS(SVGNS, tag);
  for (const [k, v] of Object.entries(attrs || {})) e.setAttribute(k, String(v));
  return e;
}

/** The last 60 s of totals (history: up to 120 values at 2 Hz, oldest first), with a hover read-out. */
function sparkline(patches) {
  const W = 150;
  const H = 54;
  const N = 120;
  const step = W / (N - 1);
  const root = svg('svg', { width: W, height: H, viewBox: `0 0 ${W} ${H}`, class: 'xr-spark-svg', role: 'img', 'aria-label': 'Total delay over the last 60 seconds' });
  const area = svg('path', { class: 'xr-spark-area' });
  const line = svg('path', { class: 'xr-spark-line' });
  const hair = svg('line', { class: 'xr-spark-hair', y1: 0, y2: H, visibility: 'hidden' });
  const dot = svg('circle', { class: 'xr-spark-dot', r: 4 });
  const hdot = svg('circle', { class: 'xr-spark-dot', r: 4, visibility: 'hidden' });
  root.append(area, line, hair, dot, hdot);
  const cap = h('div', { class: 'xr-spark-cap' });
  let data = [];
  let pts = [];
  let hover = -1;
  let idle = '';
  const show = () => {
    if (hover < 0 || hover >= pts.length) {
      hair.setAttribute('visibility', 'hidden');
      hdot.setAttribute('visibility', 'hidden');
      set(cap, idle);
      return;
    }
    const [px, py] = pts[hover];
    hair.setAttribute('x1', px); hair.setAttribute('x2', px); hair.setAttribute('visibility', 'visible');
    hdot.setAttribute('cx', px); hdot.setAttribute('cy', py); hdot.setAttribute('visibility', 'visible');
    const ago = (pts.length - 1 - hover) / 2;
    set(cap, `${ago ? `${ago.toFixed(ago < 10 ? 1 : 0)} s ago` : 'now'} · ${ms(data[hover])} ms`);
  };
  patches.push(x => {
    data = (Array.isArray(x.history) ? x.history : []).filter(num).slice(-N);
    if (!data.length && num(x.total)) data = [x.total];
    if (!data.length) { line.setAttribute('d', ''); area.setAttribute('d', ''); set(cap, ''); return; }
    let lo = Math.min(...data);
    let hi = Math.max(...data);
    if (hi - lo < 8) { const mid = (hi + lo) / 2; lo = mid - 4; hi = mid + 4; } // calm data stays calm
    const top = 6;
    const bottom = H - 6;
    const x0 = W - (data.length - 1) * step;
    pts = data.map((v, i) => [x0 + i * step, bottom - ((v - lo) / (hi - lo)) * (bottom - top)]);
    const d = pts.map(([px, py], i) => `${i ? 'L' : 'M'}${px.toFixed(1)} ${py.toFixed(1)}`).join('');
    line.setAttribute('d', d);
    area.setAttribute('d', pts.length > 1 ? `${d}L${W} ${H}L${x0.toFixed(1)} ${H}Z` : '');
    const [lx, ly] = pts[pts.length - 1];
    dot.setAttribute('cx', lx); dot.setAttribute('cy', ly);
    const secs = Math.round(data.length / 2);
    idle = data.length > 1 ? `last ${secs >= 59 ? '60' : secs} s · ${Math.round(Math.min(...data))}–${Math.round(Math.max(...data))} ms` : 'collecting…';
    show();
  });
  root.addEventListener('pointermove', e => {
    if (pts.length < 2) return;
    const r = root.getBoundingClientRect();
    const px = ((e.clientX - r.left) / r.width) * W;
    hover = Math.max(0, Math.min(pts.length - 1, Math.round((px - pts[0][0]) / step)));
    show();
  });
  root.addEventListener('pointerleave', () => { hover = -1; show(); });
  return h('div', { class: 'xr-spark' }, root, cap);
}

// ---------------------------------------------------------------- the biggest delay right now, and what to do

const SETTING_NAMES = {
  auto_buffer: 'Auto buffer', fast_display: 'Fast display', instant_delivery: 'Instant touches', even_turns: 'Even turns',
  phone_buffer_ms: 'Smoothing buffer', look_rate_hz: 'Camera updates', frame_stats: 'Game frame stats',
  adb_boost: 'USB priority boost', touch_timing: 'Touch timing', phone_hud: 'Phone HUD', key_smoothing: 'Key-press smoothing',
  mirror: 'Mirror', mirror_size: 'Mirror quality', smooth_mouse: 'Smooth slow mouse', wide_relands: 'Wide re-lands',
};

function actionLabel(a) {
  if (a.label) return String(a.label);
  if (a.op === 'set') {
    const n = SETTING_NAMES[a.key] || a.key;
    if (a.value === true) return `Turn on ${n}`;
    if (a.value === false) return `Turn off ${n}`;
    return `Set ${n} to ${a.value}${String(a.key).endsWith('_ms') ? ' ms' : ''}`;
  }
  return { performancePlan: 'Use the fast power plan', openLog: 'Open the log', mirrorRestart: 'Restart the mirror' }[a.op] || 'Do it';
}

function runAction(ctx, a) {
  if (a.op === 'set' && typeof a.key === 'string') ctx.setSetting(a.key, a.value);
  else if (typeof a.op === 'string') {
    const { op, label, ...rest } = a;
    ctx.ipc(op, rest);
  }
  ctx.toast?.(`${actionLabel(a)}: done`, 'good');
}

function worstSlot(ctx, patches) {
  const box = h('div', { class: 'xr-slot' });
  const msEl = h('b', { class: 'xr-worst-ms' });
  let key = null;
  let worstId = null;
  patches.push(x => {
    const tips = (Array.isArray(x.tips) ? x.tips : []).filter(t => t && typeof t === 'object' && (t.text || t.action));
    const k = JSON.stringify([x.worst?.id, x.worst?.text, tips, tips.map(t => (t.action?.op === 'set' ? ctx.S.settings[t.action.key] : null))]);
    if (k !== key && !box.matches(':active')) {
      key = k;
      worstId = x.worst?.id ?? null;
      box.replaceChildren(...[buildWorst(ctx, x, tips, msEl)].filter(Boolean));
    }
    const s = stagesOf(x).find(z => z.id === worstId);
    set(msEl, s ? `${ms(s.ms)} ms` : '');
  });
  return box;
}

function buildWorst(ctx, x, tips, msEl) {
  const w = x.worst && typeof x.worst === 'object' ? x.worst : null;
  if (!w && !tips.length) return null;
  const s = w ? stagesOf(x).find(z => z.id === w.id) : null;
  const card = h('div', { class: 'card xr-worst' },
    h('div', { class: 'xr-worst-h' },
      s ? tinted(h('i', { class: `xr-sw ${s.est ? 'est' : ''}` }), colorOf(s.id)) : ic('target', 14),
      h('span', { class: 'xr-eyebrow' }, w ? 'Biggest delay now' : 'Tips'),
      h('span', { class: 'grow' }),
      msEl),
    s ? h('div', { class: 'xr-worst-t' }, s.label) : null,
    w?.text ? h('div', { class: 'xr-worst-d' }, String(w.text)) : null,
    tips.length ? h('div', { class: 'xr-tips' }, tips.map(t => tipRow(ctx, t))) : null);
  if (s) card.style.setProperty('--c', colorOf(s.id));
  return card;
}

function tipRow(ctx, t) {
  const a = t.action && typeof t.action === 'object' && typeof t.action.op === 'string' ? t.action : null;
  const done = a && a.op === 'set' && ctx.S.settings[a.key] === a.value;
  const control = !a ? null : done
    ? h('span', { class: 'xr-done' }, ic('check', 13), `${actionLabel(a).replace(/^Turn (on|off) /, '')} is ${a.value === false ? 'off' : 'on'}`)
    : btn(actionLabel(a), { sm: true, kind: 'primary', icon: 'zap', onClick: () => runAction(ctx, a) });
  return h('div', { class: 'xr-tip' }, ic('sparkle', 14), h('div', { class: 'grow' }, h('div', null, String(t.text || '')), control ? h('div', { class: 'xr-tip-a' }, control) : null));
}

// ---------------------------------------------------------------- every stage as a waterfall

function niceStep(span) {
  return span <= 30 ? 5 : span <= 60 ? 10 : span <= 150 ? 20 : 50;
}

function chainCard(st0, patches) {
  const grid = h('div', { class: 'xr-grid', 'aria-hidden': 'true' });
  const axis = h('div', { class: 'xr-axis', 'aria-hidden': 'true' });
  const totalV = h('b', { class: 'xr-ms' });
  const rows = st0.map(s => {
    const seg = tinted(h('div', { class: `xr-seg ${s.est ? 'est' : ''}` }), colorOf(s.id));
    const msEl = h('b', { class: 'xr-ms' });
    const p95 = h('span', { class: 'xr-p95' });
    const el = h('div', { class: 'xr-row', role: 'listitem' },
      h('div', { class: 'xr-row-h' },
        tinted(h('i', { class: `xr-sw ${s.est ? 'est' : ''}` }), colorOf(s.id)),
        h('span', { class: 'xr-name' }, s.label),
        s.est ? h('span', { class: 'xr-kind', 'data-tip': 'Estimated from your settings and known rates, not measured' }, 'est') : null,
        h('span', { class: 'grow' }), p95, msEl, h('span', { class: 'xr-u' }, 'ms')),
      h('div', { class: 'xr-track' }, seg));
    return { el, seg, msEl, p95 };
  });
  let domain = 0;
  patches.push(x => {
    const st = stagesOf(x);
    const t = st.reduce((a, s) => a + s.ms, 0);
    const hist = (Array.isArray(x.history) ? x.history : []).filter(num);
    // a scale that holds still: the next round 10 ms above the worst total of the last minute
    const want = Math.max(10, Math.ceil((Math.max(t, ...hist) * 1.02) / 10) * 10);
    if (want !== domain) {
      domain = want;
      const stepMs = niceStep(domain);
      const ticks = [];
      for (let v = 0; v <= domain + 1e-9; v += stepMs) ticks.push(v);
      grid.replaceChildren(...ticks.map(v => h('i', { style: { left: `${(v / domain) * 100}%` } })));
      axis.replaceChildren(...ticks.map((v, i) => h('span', { style: { left: `${(v / domain) * 100}%` }, class: i === 0 ? 'first' : i === ticks.length - 1 ? 'last' : '' }, i === ticks.length - 1 ? `${v} ms` : String(v))));
    }
    const worst = x.worst?.id;
    let at = 0;
    st.forEach((s, i) => {
      const r = rows[i];
      if (!r) return;
      r.seg.style.left = `${(at / domain) * 100}%`;
      r.seg.style.width = `${(s.ms / domain) * 100}%`;
      at += s.ms;
      set(r.msEl, ms(s.ms));
      set(r.p95, s.p95 != null ? `p95 ${ms(s.p95)}` : '');
      r.el.classList.toggle('worst', s.id === worst);
      r.el.dataset.tip = `${s.label}: ${ms(s.ms)} ms${s.p95 != null ? `, p95 ${ms(s.p95)} ms` : ''} · ${s.est ? 'estimated' : 'measured'}${s.hint ? ` · ${s.hint}` : ''}`;
      r.el.setAttribute('aria-label', r.el.dataset.tip);
    });
    set(totalV, ms(totalOf(x, st)));
  });
  return h('div', { class: 'card xr-chain' },
    h('div', { class: 'card-h' }, ic('gantt', 16), h('h3', null, 'Every stage'), h('span', { class: 'xr-legend-mini' }, h('i', { class: 'xr-sw neutral' }), 'measured', h('i', { class: 'xr-sw est neutral' }), 'estimated')),
    h('div', { class: 'xr-wf', role: 'list' }, grid, rows.map(r => r.el), axis),
    h('div', { class: 'xr-wf-total' }, h('span', null, 'Total, mouse to screen'), h('span', { class: 'grow' }), totalV, h('span', { class: 'xr-u' }, 'ms')));
}

// ---------------------------------------------------------------- vitals

const THERMAL = ['normal', 'light', 'moderate', 'severe', 'critical', 'emergency', 'shutdown'];
const lv3 = (v, good, warn, up) => (up ? (v >= good ? 'good' : v >= warn ? 'warn' : 'bad') : (v <= good ? 'good' : v <= warn ? 'warn' : 'bad'));

const TILES = [
  {
    label: 'Game', unit: 'fps', get: x => x.game?.fps, fmt: v => v.toFixed(v < 100 ? 1 : 0),
    sub: (x, ctx) => (x.game ? `frame p50 ${ms(x.game.p50)} · p95 ${ms(x.game.p95)} ms` : ctx.S.settings.frame_stats === false ? 'Game frame stats are off' : 'No game frames yet'),
    level: v => lv3(v, 55, 40, true), words: ['low', 'very low'],
  },
  {
    label: 'Frame pacing', unit: '% uneven', get: x => x.game?.jank, fmt: v => v.toFixed(1),
    sub: () => 'frames over 1.5× usual', level: v => lv3(v, 3, 8), words: ['uneven', 'choppy'],
  },
  {
    label: 'Display', unit: 'Hz', get: x => x.game?.refresh, fmt: v => String(Math.round(v)),
    sub: x => (!num(x.game?.refresh) ? 'refresh rate' : x.game.refresh >= 110 ? 'fast refresh is on' : 'the phone slowed the screen'),
    level: v => lv3(v, 110, 85, true), words: ['slowed', 'slow'],
  },
  {
    label: 'Screen queue', unit: 'ms', get: x => x.game?.queue, fmt: ms,
    sub: () => 'frame handed over → shown', level: v => lv3(v, 25, 40), words: ['long', 'very long'],
  },
  {
    label: 'USB round trip', unit: 'ms', get: x => x.link?.rtt, fmt: ms,
    sub: x => (num(x.link?.rttP99) ? `p99 ${ms(x.link.rttP99)} ms` : 'PC → phone → PC'),
    level: (v, x) => lv3(num(x.link?.rttP99) ? x.link.rttP99 : v, 5, 15), words: ['spiky', 'stalling'],
  },
  {
    label: 'Late touches', unit: '%', get: x => x.link?.latePct, fmt: v => v.toFixed(1),
    sub: x => (num(x.link?.buffer) ? `buffer ${ms(x.link.buffer)} ms${x.link.auto ? ' · auto' : ''}` : 'after their slot'),
    level: v => lv3(v, 1.5, 5), words: ['high', 'very high'],
  },
  {
    label: 'USB stalls', unit: '', get: x => x.link?.stalls, fmt: v => String(Math.round(v)),
    sub: () => 'round trips over 50 ms', level: v => lv3(v, 0, 2), words: ['some', 'many'],
  },
  {
    label: 'Phone', unit: '°C', get: x => x.phone?.temp, fmt: v => v.toFixed(1),
    sub: x => {
      const p = x.phone || {};
      const parts = [];
      if (num(p.thermal) && p.thermal >= 0) parts.push(`thermal ${THERMAL[p.thermal] || p.thermal}`);
      if (num(p.battery) && p.battery >= 0) parts.push(`battery ${Math.round(p.battery)} %`);
      if (num(p.cpuTemp)) parts.push(`CPU ${p.cpuTemp.toFixed(0)} °C`);
      return parts.join(' · ') || 'battery temperature';
    },
    level: (v, x) => {
      const th = num(x.phone?.thermal) ? x.phone.thermal : 0;
      if (th >= 3 || v >= 46) return 'bad';
      if (th >= 1 || v >= 42) return 'warn';
      return 'good';
    },
    words: ['warm', 'hot'],
  },
];

function tilesGrid(ctx, patches) {
  const grid = h('div', { class: 'xr-tiles' });
  for (const T of TILES) {
    const val = h('span', { class: 'xr-tile-v' });
    const sub = h('div', { class: 'xr-tile-s' });
    const dot = h('span', { class: 'dot' });
    const word = h('span', { class: 'xr-tile-w' });
    const tile = h('div', { class: 'xr-tile' },
      h('div', { class: 'xr-tile-h' }, h('span', null, T.label), h('span', { class: 'grow' }), word, dot),
      h('div', { class: 'xr-tile-n' }, val, T.unit ? h('span', { class: 'xr-tile-u' }, T.unit) : null),
      sub);
    patches.push(x => {
      const v = T.get(x);
      const has = num(v) && !(T.label === 'Phone' && v <= -100);
      set(val, has ? T.fmt(v) : '--');
      set(sub, T.sub(x, ctx) || '');
      const lv = has ? T.level(v, x) : '';
      const cls = `dot ${lv}`;
      if (dot.className !== cls) dot.className = cls;
      set(word, lv === 'warn' ? T.words[0] : lv === 'bad' ? T.words[1] : '');
      tile.dataset.level = lv;
    });
    grid.append(tile);
  }
  return grid;
}

// ---------------------------------------------------------------- camera gain

function cameraCard(patches) {
  const big = h('span', { class: 'xr-cam-n' });
  const say = h('div', { class: 'xr-cam-say' });
  const fill = h('div', { class: 'xr-meter-fill' });
  const knob = h('div', { class: 'xr-meter-knob' });
  const meter = h('div', { class: 'xr-meter' },
    h('div', { class: 'xr-meter-track' }, fill, h('i', { class: 'xr-meter-mid' }), knob),
    h('div', { class: 'xr-meter-scale' }, h('span', null, '×0.5 slower'), h('span', null, '×1'), h('span', null, 'faster ×2')));
  const detail = h('div', { class: 'xr-cam-d' });
  const chip = h('span', { class: 'xr-chip' });
  patches.push(x => {
    const c = x.camera && typeof x.camera === 'object' ? x.camera : null;
    const down = !!c?.down;
    const g = c && num(c.netGain) && c.netGain > 0 ? c.netGain : 1;
    const pos = down ? Math.max(-1, Math.min(1, Math.log2(g))) : 0; // -1..1 = x0.5..x2 on a log scale
    fill.style.left = `${50 + Math.min(0, pos) * 50}%`;
    fill.style.width = `${Math.abs(pos) * 50}%`;
    knob.style.left = `${50 + pos * 50}%`;
    const dev = g - 1;
    meter.dataset.level = !down ? 'idle' : Math.abs(dev) <= 0.15 ? 'ok' : Math.abs(dev) <= 0.5 ? 'warn' : 'bad';
    set(big, down ? `×${g.toFixed(2)}` : '×1.00');
    let text;
    if (!c) text = 'No camera data yet';
    else if (!down) text = 'Camera finger is up: the next turn starts fresh';
    else if (Math.abs(dev) <= 0.15) text = 'About the same speed as a fresh touch';
    else if (g >= 2) text = `Turns ${g.toFixed(1)}× as fast as a fresh touch`;
    else text = `Turns ${Math.round(Math.abs(dev) * 100)} % ${dev > 0 ? 'faster' : 'slower'} than a fresh touch`;
    set(say, text);
    const ff = c && num(c.gameGain) && c.gameGain > 0 ? c.gameGain : null;
    set(detail, !c ? '' : down
      ? `Finger ${num(c.dist) ? Math.round(Math.abs(c.dist)) : '--'} px from where it landed · the game ×${ff ? ff.toFixed(2) : '--'}${ff ? ` · PhoneKey’s long-drag fix ÷${(ff / g).toFixed(2)}` : ''}`
      : 'The game turns faster the farther a finger slides; PhoneKey’s long-drag fix evens that out.');
    set(chip, c && num(c.relands) ? `${c.relands} re-lands` : '');
  });
  return h('div', { class: 'card xr-cam' },
    h('div', { class: 'card-h' }, ic('camera', 16), h('h3', null, 'Camera gain'), chip),
    h('div', { class: 'xr-cam-top' }, big, say),
    meter,
    detail);
}
