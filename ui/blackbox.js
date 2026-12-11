// PhoneKey 32: the black box viewer. Lists blackbox\*.json (F10 / button) and blackbox\auto\*.json (glitch watch),
// shows the app's analysis of one (analyze.rs): a timeline of every finger's x position against the game's stick
// line, the keys, mouse look, re-lands and the findings. Optional: "Ask Claude" sends the analysis text (never a
// screenshot, never the raw file) to the Anthropic API with the tester's own key, kept only in this PC's WebView
// storage. Nothing is sent unless the tester presses that button.
import { h, ic, btn, modal, toast } from './ui.js';

const ROLE_COLOR = { camera: '#22d3ee', stick: '#4da3ff', fire: '#ff4d5e', button: '#ffb020', cursor: '#b4bccb' };
const LEVEL_COLOR = { high: '#ff4d5e', medium: '#ffb020', info: '#6c7485' };
const KEY_KEY = 'pk.claudeKey';
const MODEL = 'claude-opus-5-5';

let ctx = null; // { ipc } from app.js
const V = { files: [], name: '', data: null, error: '', cursor: null, busy: false, answer: '', asking: false, root: null };

export function initBlackBox(c) { ctx = c; }

// messages from the app
export const bbHandlers = {
  bbList(m) {
    V.files = m.files || [];
    if (!V.name && V.files.length) open(V.files[0].name);
    render();
  },
  bbAnalysis(m) {
    if (m.name !== V.name) return;
    V.busy = false;
    V.data = m.data || null;
    V.error = m.error || '';
    V.cursor = null;
    V.answer = '';
    render();
  },
};

/** A save happened (toast from the engine): refresh the list if the viewer is open. */
export function bbSaved() { if (V.root?.isConnected) ctx.ipc('bb.list'); }

function open(name) {
  V.name = name;
  V.busy = true;
  V.data = null;
  V.error = '';
  ctx.ipc('bb.open', { name });
}

export function openBlackBox() {
  V.name = '';
  V.data = null;
  modal('Black box', close => {
    V.root = h('div', { class: 'bbx-root' });
    ctx.ipc('bb.list');
    render();
    return V.root;
  }, { cls: 'bbx', onClose: () => { V.root = null; } });
}

function fmtName(n) {
  const f = n.split('/').pop().replace('.json', '');
  const m = f.match(/^(\d{4})-(\d\d)-(\d\d)_(\d\d)-(\d\d)-(\d\d)/);
  return m ? `${m[3]}/${m[2]} ${m[4]}:${m[5]}:${m[6]}` : f;
}

function render() {
  if (!V.root) return;
  const list = h('div', { class: 'bbx-list' },
    V.files.length ? null : h('div', { class: 'note' }, 'No black box files yet. Press F10 in a game when something feels wrong, or double-tap the mouse look key: the glitch watch saves by itself.'),
    V.files.map(f => {
      const b = h('button', { class: `bbx-file ${f.name === V.name ? 'cur' : ''}` },
        h('span', null, fmtName(f.name)),
        h('span', { class: `bbx-tag ${f.auto ? 'auto' : ''}` }, f.auto ? 'auto' : 'F10'));
      b.addEventListener('click', () => { open(f.name); render(); });
      return b;
    }));
  const tools = h('div', { class: 'btnrow' },
    btn('Refresh', { icon: 'refresh', sm: true, kind: 'ghost', onClick: () => ctx.ipc('bb.list') }),
    btn('Open folder', { icon: 'folder', sm: true, kind: 'ghost', onClick: () => ctx.ipc('bb.folder') }));
  let main;
  if (V.busy) main = h('div', { class: 'note' }, 'Reading…');
  else if (V.error) main = h('div', { class: 'callout warn' }, ic('alert', 15), h('div', null, V.error));
  else if (!V.data) main = h('div', { class: 'note' }, V.files.length ? 'Pick a file.' : '');
  else main = detail(V.data);
  V.root.replaceChildren(h('div', { class: 'bbx-side' }, tools, list), h('div', { class: 'bbx-main' }, main));
}

function detail(d) {
  const m = d.meta || {};
  const st = d.stats || {};
  const head = h('div', { class: 'bbx-head' },
    h('div', { class: 'bbx-headline' }, d.headline),
    h('div', { class: 'note' }, `${m.saved_at} · ${m.app} · ${m.trigger} · ${Math.round((m.t1 - m.t0) * 10) / 10} s · camera on the left half ${st.camera_left_ms} ms${st.link ? ' · ' + st.link : ''}`));
  const canvas = h('canvas', { class: 'bbx-canvas' });
  const legend = h('div', { class: 'bbx-legend' },
    Object.entries(ROLE_COLOR).map(([k, c]) => h('span', null, h('i', { style: { background: c } }), k)),
    h('span', null, h('i', { style: { background: '#ff4d5e', height: '2px' } }), 'stick line 0.50'),
    h('span', { class: 'muted' }, 'hover for values · click a finding to mark it'));
  const tip = h('div', { class: 'bbx-tip' });
  const wrap = h('div', { class: 'bbx-plot' }, canvas, tip);
  const finds = h('div', { class: 'bbx-finds' }, (d.findings || []).map(f => {
    const r = h('button', { class: 'bbx-find' },
      h('span', { class: 'bbx-dot', style: { background: LEVEL_COLOR[f.level] || '#888' } }),
      h('span', { class: 'mono bbx-t' }, `${f.t.toFixed(2)} s`),
      h('span', null, h('b', null, f.title), h('small', null, f.detail)));
    r.addEventListener('click', () => { V.cursor = f.t; draw(canvas, d); });
    return r;
  }));
  const sum = h('details', { class: 'bbx-sum' }, h('summary', null, 'Full text summary'), h('pre', null, d.summary));
  const copy = btn('Copy summary', { icon: 'copy', sm: true, kind: 'ghost', onClick: () => { navigator.clipboard?.writeText(d.summary).then(() => toast('Copied', 'good')); } });
  const ai = aiCard(d);
  requestAnimationFrame(() => { draw(canvas, d); hover(canvas, tip, d); });
  return h('div', { class: 'stack' }, head, wrap, legend, finds, h('div', { class: 'btnrow' }, copy), sum, ai);
}

// ---------------------------------------------------------------- the timeline

function layout(c, d) {
  const W = c.clientWidth, H = c.clientHeight;
  const keys = [...new Set((d.keys || []).map(k => k[1]))].slice(0, 9);
  const padL = 64, padR = 10, top = 14;
  const plotH = Math.max(140, H - 40 - keys.length * 13);
  const t0 = d.meta.t0, t1 = Math.max(d.meta.t1, d.meta.t0 + 0.1);
  const X = t => padL + ((t - t0) / (t1 - t0)) * (W - padL - padR);
  const Y = x => top + (1 - Math.min(1.15, Math.max(-0.15, x))) / 1.3 * plotH + plotH * 0.115;
  return { W, H, keys, padL, padR, top, plotH, t0, t1, X, Y, laneY: top + plotH + 18 };
}

function draw(c, d) {
  const dpr = window.devicePixelRatio || 1;
  c.width = c.clientWidth * dpr;
  c.height = c.clientHeight * dpr;
  const g = c.getContext('2d');
  g.setTransform(dpr, 0, 0, dpr, 0, 0);
  const L = layout(c, d);
  g.clearRect(0, 0, L.W, L.H);
  g.font = '11px "Segoe UI", sans-serif';
  // left half
  g.fillStyle = 'rgba(77,163,255,.07)';
  g.fillRect(L.padL, L.Y(0.5), L.W - L.padL - L.padR, L.Y(0) - L.Y(0.5));
  // grid: screen x 0, 0.5, 1
  for (const v of [0, 0.25, 0.5, 0.75, 1]) {
    g.strokeStyle = v === 0.5 ? 'rgba(255,77,94,.8)' : 'rgba(255,255,255,.07)';
    g.setLineDash(v === 0.5 ? [5, 4] : []);
    g.beginPath(); g.moveTo(L.padL, L.Y(v)); g.lineTo(L.W - L.padR, L.Y(v)); g.stroke();
    g.fillStyle = '#6c7485';
    g.fillText(v === 0.5 ? 'x 0.50' : `x ${v}`, 6, L.Y(v) + 4);
  }
  g.setLineDash([]);
  g.fillStyle = '#6c7485';
  g.fillText('left half', 6, L.Y(0.25) + 16);
  // look off spans
  const looks = d.looks || [];
  for (let i = 0; i < looks.length; i++) {
    if (looks[i][1]) continue;
    const a = looks[i][0], b = i + 1 < looks.length ? looks[i + 1][0] : L.t1;
    g.fillStyle = 'rgba(255,255,255,.06)';
    g.fillRect(L.X(a), L.top, Math.max(1, L.X(b) - L.X(a)), L.plotH);
  }
  for (const [a, b] of d.pairs || []) {
    g.fillStyle = 'rgba(255,77,94,.25)';
    g.fillRect(L.X(a) - 1, L.top, Math.max(3, L.X(b) - L.X(a) + 2), L.plotH);
  }
  // time ticks
  g.fillStyle = '#6c7485';
  for (let t = Math.ceil(L.t0); t <= L.t1; t += 1) {
    const x = L.X(t);
    g.fillRect(x, L.top + L.plotH, 1, 4);
    if (t % 2 === 0) g.fillText(`${t}s`, x - 8, L.top + L.plotH + 14 + L.keys.length * 13 + 12);
  }
  // strokes
  for (const s of d.strokes || []) {
    g.strokeStyle = ROLE_COLOR[s.role] || '#888';
    g.lineWidth = s.role === 'camera' || s.role === 'stick' ? 1.6 : 2.2;
    g.beginPath();
    s.pts.forEach((p, i) => { const x = L.X(p[0]), y = L.Y(p[1]); if (i) g.lineTo(x, y); else g.moveTo(x, y); });
    if (!s.ended && s.pts.length) g.lineTo(L.X(s.t1), L.Y(s.pts[s.pts.length - 1][1]));
    g.stroke();
    if (s.pts.length && Math.abs(s.pts[0][0] - s.t0) < 1e-6) {
      g.fillStyle = g.strokeStyle;
      g.beginPath(); g.arc(L.X(s.pts[0][0]), L.Y(s.pts[0][1]), 2.6, 0, 7); g.fill();
    }
  }
  g.lineWidth = 1;
  // key lanes
  L.keys.forEach((k, i) => {
    const y = L.laneY + i * 13;
    g.fillStyle = '#a3abba';
    g.fillText(k.length > 10 ? k.slice(0, 10) : k, 6, y + 8);
    g.fillStyle = 'rgba(34,211,238,.55)';
    let down = null;
    for (const [t, name, dn] of d.keys) {
      if (name !== k) continue;
      if (dn) down = t;
      else { g.fillRect(L.X(down ?? L.t0), y, Math.max(2, L.X(t) - L.X(down ?? L.t0)), 9); down = null; }
    }
    if (down !== null) g.fillRect(L.X(down), y, Math.max(2, L.X(L.t1) - L.X(down)), 9);
  });
  // findings
  for (const f of d.findings || []) {
    if (f.level === 'info') continue;
    const x = L.X(f.t);
    g.fillStyle = LEVEL_COLOR[f.level];
    g.beginPath(); g.moveTo(x - 5, 2); g.lineTo(x + 5, 2); g.lineTo(x, 10); g.fill();
  }
  if (V.cursor !== null) {
    g.strokeStyle = '#eceff4';
    g.beginPath(); g.moveTo(L.X(V.cursor), 0); g.lineTo(L.X(V.cursor), L.H); g.stroke();
  }
}

function hover(c, tip, d) {
  c.addEventListener('mousemove', e => {
    const L = layout(c, d);
    const r = c.getBoundingClientRect();
    const mx = e.clientX - r.left;
    if (mx < L.padL) { tip.style.display = 'none'; return; }
    const t = L.t0 + ((mx - L.padL) / (L.W - L.padL - L.padR)) * (L.t1 - L.t0);
    const lines = [`${t.toFixed(3)} s`];
    for (const s of d.strokes || []) {
      if (t < s.t0 || t > s.t1 || !s.pts.length) continue;
      let p = s.pts[0];
      for (const q of s.pts) { if (q[0] <= t) p = q; else break; }
      lines.push(`${s.owner} #${s.pointer}: x ${p[1].toFixed(3)}, y ${p[2].toFixed(3)}`);
    }
    const held = new Set();
    for (const [tk, k, dn] of d.keys || []) { if (tk > t) break; if (dn) held.add(k); else held.delete(k); }
    if (held.size) lines.push(`keys: ${[...held].join(' + ')}`);
    tip.textContent = lines.join('\n');
    tip.style.display = 'block';
    tip.style.left = `${Math.min(mx + 14, L.W - 230)}px`;
    tip.style.top = `${e.clientY - r.top + 10}px`;
  });
  c.addEventListener('mouseleave', () => { tip.style.display = 'none'; });
  new ResizeObserver(() => draw(c, d)).observe(c);
}

// ---------------------------------------------------------------- Ask Claude (optional, the tester's own key)

function aiCard(d) {
  const key = localStorage.getItem(KEY_KEY) || '';
  const out = h('div', { class: 'bbx-answer' }, V.answer || null);
  const ask = btn(V.asking ? 'Asking…' : 'Ask Claude what happened', {
    icon: 'sparkle', sm: true, kind: 'primary', disabled: V.asking,
    onClick: () => key ? askClaude(d) : keyDialog(() => askClaude(d)),
  });
  const forget = key ? btn('Forget my key', { icon: 'x', sm: true, kind: 'ghost', onClick: () => { localStorage.removeItem(KEY_KEY); toast('API key removed from this PC', 'info'); render(); } }) : null;
  return h('div', { class: 'card' },
    h('div', { class: 'card-h' }, ic('sparkle', 16), h('h3', null, 'Ask Claude (optional)')),
    h('div', { class: 'note' }, 'Sends this analysis (the text above, the key presses in the file and the finger moves around the findings) to Anthropic with your own API key, and shows Claude\'s reading of it. No screenshots, no account data. Off until you press the button.'),
    h('div', { class: 'btnrow' }, ask, forget), out);
}

function keyDialog(then) {
  modal('Anthropic API key', close => {
    const input = h('input', { class: 'input', type: 'password', placeholder: 'sk-ant-…', autocomplete: 'off' });
    const ok = () => {
      const v = input.value.trim();
      if (!v.startsWith('sk-ant-')) { toast('That does not look like an Anthropic API key', 'warn'); return; }
      localStorage.setItem(KEY_KEY, v);
      close();
      then();
    };
    input.addEventListener('keydown', e => { if (e.key === 'Enter') ok(); });
    return h('div', null,
      h('p', { class: 'dim', style: { margin: '0 0 10px' } }, 'The key is kept in PhoneKey\'s WebView storage on this PC only (not in settings or black box files). Make one at console.anthropic.com. Each question costs a few cents.'),
      input,
      h('div', { class: 'mf' }, btn('Cancel', { kind: 'ghost', onClick: close }), btn('Save and ask', { kind: 'primary', onClick: ok })));
  });
}

const SYSTEM = `You help a player using PhoneKey, a Windows app that turns PC keyboard and mouse input into touches on an Android phone for a mobile game. You read the app's own analysis of a 15-second "black box" recording and explain, in plain, short English for a gamer, what most likely went wrong and what to try.

Facts about PhoneKey:
- Screen positions are fractions of the width (x) and height (y). The profile's controls are placed on a screenshot: a camera control (one finger that the mouse drags while mouse look is on), a joystick (one finger driven by WASD), buttons and macros.
- In many games the movement stick takes any finger that lands on the left half of the screen, so a camera finger that drifts there on long left turns can end up steering. PhoneKey's "Sprint guard" keeps the camera finger off the left half after the sprint key, and re-lands the camera finger at its start point when needed.
- Pressing the mouse-look key twice quickly gives the camera a fresh finger; the app marks this as the "fix gesture".
- The camera finger lifts and lands again after short rests and at the screen edge; a game sees each landing as a new touch.

Rules: say what the recording shows and what it does not; separate facts from guesses; do not invent numbers; never suggest anything that automates aiming, recoil or firing. Keep it under 250 words. End with 1-3 concrete things to try.`;

function context(d) {
  // finger samples within 1.5 s of each high/medium finding, at most 60 lines
  const marks = (d.findings || []).filter(f => f.level !== 'info').map(f => f.t);
  const lines = [];
  for (const s of d.strokes || []) {
    for (const p of s.pts) {
      if (!marks.some(t => Math.abs(p[0] - t) < 1.5)) continue;
      lines.push([p[0], `${p[0].toFixed(3)} ${s.owner}#${s.pointer} x ${p[1].toFixed(3)} y ${p[2].toFixed(3)}`]);
    }
  }
  lines.sort((a, b) => a[0] - b[0]);
  const step = Math.max(1, Math.ceil(lines.length / 60));
  const keys = (d.keys || []).map(([t, k, dn]) => `${t.toFixed(3)} key ${k} ${dn ? 'down' : 'up'}`);
  return `${d.summary}\n\nKey presses:\n${keys.slice(-80).join('\n')}\n\nFinger samples near the findings (time, owner#pointer, position):\n${lines.filter((_, i) => i % step === 0).map(l => l[1]).join('\n')}`;
}

async function askClaude(d) {
  const key = localStorage.getItem(KEY_KEY);
  if (!key || V.asking) return;
  V.asking = true;
  V.answer = '';
  render();
  try {
    const r = await fetch('https://api.anthropic.com/v1/messages', {
      method: 'POST',
      headers: {
        'content-type': 'application/json',
        'x-api-key': key,
        'anthropic-version': '2026-10-21',
        'anthropic-beta': 'server-side-fallback-2026-07-01',
        'anthropic-dangerous-direct-browser-access': 'true',
      },
      body: JSON.stringify({
        model: MODEL,
        max_tokens: 16000,
        fallbacks: 'default',
        system: SYSTEM,
        messages: [{ role: 'user', content: context(d) }],
      }),
    });
    const j = await r.json().catch(() => ({}));
    if (!r.ok) {
      const msg = j?.error?.message || `HTTP ${r.status}`;
      V.answer = r.status === 401 ? `The API key was refused (${msg}). Use "Forget my key" and enter it again.` : `Claude could not answer: ${msg}`;
    } else if (j.stop_reason === 'refusal') {
      V.answer = 'Claude declined to answer this one.';
    } else {
      V.answer = (j.content || []).filter(b => b.type === 'text').map(b => b.text).join('\n').trim() || '(empty answer)';
    }
  } catch (e) {
    V.answer = `Could not reach the Anthropic API: ${e.message || e}`;
  }
  V.asking = false;
  render();
}
