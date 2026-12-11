// PhoneKey 32 layout editor: draws the controls over the phone picture (play and edit), and in edit mode lets you
// move, resize, add, bind and delete them, edit macro steps, with undo / redo and automatic saving.
import { h, ic, btn, ibtn, toggle, seg, slider, row, card, field, popover, menuItems, confirm, round } from './ui.js';

const NS = 'http://www.w3.org/2000/svg';
const s = (tag, attrs = {}, ...kids) => {
  const el = document.createElementNS(NS, tag);
  for (const [k, v] of Object.entries(attrs)) if (v !== undefined && v !== null) el.setAttribute(k, v);
  for (const k of kids) if (k) el.append(k);
  return el;
};

export const TYPES = {
  tap: { title: 'Tap', icon: 'tap', color: 'var(--c-tap)' },
  joystick: { title: 'Joystick', icon: 'joystick', color: 'var(--c-joystick)' },
  look: { title: 'Camera', icon: 'camera', color: 'var(--c-look)' },
  macro: { title: 'Macro', icon: 'macro', color: 'var(--c-macro)' },
  android_key: { title: 'Android key', icon: 'android', color: 'var(--c-android_key)' },
};

const DEFAULTS = {
  tap: { key: null, mode: 'hold', size: 0.05, label: '', rate: 15, repeat_count: 0, aim_drag: false, recenter_camera: false },
  joystick: { radius: 0.13, up: 'w', left: 'a', down: 's', right: 'd', modifier_key: null, modifier_scale: 0.5, label: 'Move' },
  look: { range: 1.0, offscreen: true, sens_x: 1.0, sens_y: 1.0, invert_y: false, far_damping: 0.0, far_curve: null, start_kick: 0.0, style: 'phonekey', label: 'Camera' },
  android_key: { key: null, android_key: 'BACK', label: '' },
  macro: { key: null, steps: [], release_steps: [], label: '', recenter_camera: false, play: 'once' },
};

const clone = v => JSON.parse(JSON.stringify(v));
const clamp01 = v => Math.min(1, Math.max(0, v));
const num = (v, d) => (typeof v === 'number' && Number.isFinite(v) ? v : d);

export function controlName(c) {
  return (c.label && String(c.label).trim()) || TYPES[c.type]?.title || c.type;
}

export function boundKeys(c) {
  if (c.type === 'joystick') return ['up', 'left', 'down', 'right'].map(k => c[k]).filter(Boolean);
  if (c.type === 'look') return [];
  return c.key ? [c.key] : [];
}

/** The screen points a macro step touches (for drawing and dragging). */
export function stepPoints(step) {
  const pt = v => (Array.isArray(v) && v.length >= 2 ? [num(v[0], 0), num(v[1], 0)] : null);
  if (step.taps) return step.taps.map(pt).filter(Boolean);
  if (step.swipe) {
    const v = step.swipe;
    if (Array.isArray(v[0])) return [pt(v[0]), pt(v[1])].filter(Boolean);
    return [[num(v[0], 0), num(v[1], 0)], [num(v[2], 0), num(v[3], 0)]];
  }
  if (step.tap) return [pt(step.tap)].filter(Boolean);
  if (step.hold) return [pt(step.hold)].filter(Boolean);
  return [];
}

function setStepPoint(step, k, x, y) {
  x = round(x, 4); y = round(y, 4);
  if (step.taps) { step.taps[k] = [x, y]; return; }
  if (step.swipe) {
    if (!Array.isArray(step.swipe[0])) {
      const v = step.swipe;
      step.secs = v.length > 4 ? v[4] : (step.secs ?? 0.2);
      step.swipe = [[v[0], v[1]], [v[2], v[3]]];
    }
    step.swipe[k] = [x, y];
    return;
  }
  if (step.tap) { step.tap = [x, y]; return; }
  if (step.hold) { step.hold = [x, y, step.hold[2] ?? 0.2]; }
}

export function describeStep(step, keyLabel) {
  if (step.tap) return ['hand', 'Tap', `at ${pos(step.tap)}`];
  if (step.taps) return ['hand', `${step.taps.length} taps at once`, step.taps.map(pos).join(' · ')];
  if (step.hold) return ['hand', `Hold ${num(step.hold[2], 0.2).toFixed(2)} s`, `at ${pos(step.hold)}`];
  if (step.swipe) { const p = stepPoints(step); const secs = Array.isArray(step.swipe[0]) ? num(step.secs, 0.2) : num(step.swipe[4], num(step.secs, 0.2)); return ['swipe', `Swipe ${secs.toFixed(2)} s`, p.length === 2 ? `${pos(p[0])} → ${pos(p[1])}` : '']; }
  if (step.wait !== undefined) return ['wait', `Wait ${num(step.wait, 0).toFixed(2)} s`, ''];
  if (step.key !== undefined) {
    const a = step.action || 'press';
    return ['keyboard', `Key ${step.key ? keyLabel(step.key) : '(none)'} · ${a}`, a === 'press' ? `${num(step.secs, 0.05).toFixed(2)} s` : (a === 'down' ? 'held until a later "up"' : 'let go')];
  }
  if (step.mouse !== undefined) return ['mouse', `Mouse look: ${step.mouse}`, ''];
  if (step.track) {
    const n = step.track.filter(e => e[1] === 'd').length;
    const last = step.track.length ? num(step.track[step.track.length - 1][0], 0) : 0;
    return ['record', 'Recorded touches', `${n} touches, ${last.toFixed(1)} s`];
  }
  return ['info', 'Unknown step', JSON.stringify(step).slice(0, 40)];
}
const pos = p => `${(num(p[0], 0) * 100).toFixed(1)}%, ${(num(p[1], 0) * 100).toFixed(1)}%`;

// ---------- drawing ----------

function capText(g, x, y, text, opts = {}) {
  const w = Math.max(opts.min ?? 22, 9 + text.length * 7.2);
  const hgt = opts.h ?? 20;
  g.append(s('rect', { class: 'cap', x: x - w / 2, y: y - hgt / 2, width: w, height: hgt, rx: 6 }));
  const t = s('text', { x, y: y + 0.5 });
  t.textContent = text;
  g.append(t);
}

/**
 * Draw the profile's controls into `svg` (sized w x h CSS px).
 * ctx: { profile, w, h, edit, sel, selStep, held: Set, keyLabel, showLabels }
 */
export function drawOverlay(svg, ctx) {
  const { profile, w, h: H, edit, sel, keyLabel } = ctx;
  svg.replaceChildren();
  if (!profile || !w || !H) return;
  svg.setAttribute('viewBox', `0 0 ${w} ${H}`);
  const unit = Math.min(w, H);
  const held = ctx.held || new Set();
  const controls = profile.controls || [];
  let deferred = null; // the selected macro's step points go on top of everything
  const order = controls.map((c, i) => i).sort((a, b) => (controls[a].type === 'joystick' ? -1 : 0) - (controls[b].type === 'joystick' ? -1 : 0));
  for (const i of order) {
    const c = controls[i];
    const cx = num(c.x, 0.5) * w;
    const cy = num(c.y, 0.5) * H;
    const g = s('g', { class: `ctl t-${c.type} ${sel === i ? 'sel' : ''}`, 'data-i': i });
    const isHeld = boundKeys(c).some(k => held.has(k));
    if (isHeld) g.classList.add('held');
    let r = 14;
    if (c.type === 'tap') {
      r = Math.max(11, num(c.size, 0.05) * unit);
      g.append(s('circle', { class: 'ring', cx, cy, r }));
      capText(g, cx, cy, c.key ? keyLabel(c.key) : '?');
      if (c.aim_drag) g.append(s('circle', { cx: cx + r * 0.72, cy: cy - r * 0.72, r: 3.5, fill: 'var(--c-look)' }));
    } else if (c.type === 'joystick') {
      r = Math.max(16, num(c.radius, 0.13) * unit);
      g.append(s('circle', { class: 'ring', cx, cy, r }));
      g.append(s('circle', { cx, cy, r: Math.max(6, r * 0.22), fill: 'rgba(56,217,127,.25)', stroke: 'var(--c-joystick)', 'stroke-width': 1.5 }));
      const d = r * 0.66;
      const keysAt = [['up', 0, -d], ['left', -d, 0], ['down', 0, d], ['right', d, 0]];
      for (const [k, dx, dy] of keysAt) {
        const kk = s('g', {});
        if (c[k] && held.has(c[k])) kk.setAttribute('class', 'held');
        capText(kk, cx + dx, cy + dy, c[k] ? keyLabel(c[k]) : '·', { min: 20, h: 18 });
        g.append(kk);
      }
    } else if (c.type === 'look') {
      r = 13;
      const range = num(c.range, 1);
      if (range < 1) g.append(s('circle', { cx, cy, r: Math.max(8, range * unit), fill: 'none', stroke: 'var(--c-look)', 'stroke-dasharray': '5 5', opacity: .6 }));
      g.append(s('circle', { class: 'ring', cx, cy, r }));
      g.append(s('path', { d: `M${cx - 20} ${cy}h12M${cx + 8} ${cy}h12M${cx} ${cy - 20}v12M${cx} ${cy + 8}v12`, stroke: 'var(--c-look)', 'stroke-width': 2, 'stroke-linecap': 'round' }));
      g.append(s('circle', { cx, cy, r: 3, fill: 'var(--c-look)' }));
    } else if (c.type === 'macro') {
      r = 15;
      const label = c.key ? keyLabel(c.key) : '?';
      const wpx = Math.max(34, 18 + label.length * 7.2);
      g.append(s('rect', { class: 'ring', x: cx - wpx / 2 - 3, y: cy - 13, width: wpx + 6, height: 26, rx: 9 }));
      capText(g, cx, cy, label, { min: wpx - 4 });
      if (edit && sel === i) deferred = () => drawSteps(svg, c, w, H, cx, cy, ctx.selStep);
    } else if (c.type === 'android_key') {
      r = 15;
      g.append(s('rect', { class: 'ring', x: cx - 16, y: cy - 16, width: 32, height: 32, rx: 9 }));
      const t = s('text', { x: cx, y: cy - 3, style: 'font-size:8.5px;font-weight:700' });
      t.textContent = (c.android_key || 'BACK').slice(0, 6);
      g.append(t);
      const k = s('text', { x: cx, y: cy + 8, style: 'font-size:9px' });
      k.textContent = c.key ? keyLabel(c.key) : '?';
      g.append(k);
    }
    // a label only when it says something (an explicit name), or for the selected control
    const named = c.label && String(c.label).trim();
    const showLabel = edit && (sel === i || (ctx.showLabels && named));
    if (showLabel) {
      const t = s('text', { class: 'lbl', x: cx, y: cy + r + 12 });
      t.textContent = controlName(c);
      g.append(t);
    }
    if (edit && sel === i) {
      g.append(s('circle', { class: 'halo', cx, cy, r: r + 6 }));
      if (c.type === 'tap' || c.type === 'joystick') {
        const a = Math.PI / 4;
        g.append(s('circle', { class: 'handle', cx: cx + r * Math.cos(a), cy: cy + r * Math.sin(a), r: 5.5, 'data-handle': i }));
      }
    }
    svg.append(g);
  }
  if (deferred) deferred();
}

function drawSteps(svg, c, w, H, cx, cy, selStep) {
  const lists = [['steps', c.steps || []], ['release_steps', c.release_steps || []]];
  let n = 0;
  for (const [list, steps] of lists) {
    steps.forEach((st, j) => {
      n += 1;
      const pts = stepPoints(st);
      const chosen = selStep && selStep.list === list && selStep.j === j;
      pts.forEach((p, k) => {
        const px = p[0] * w;
        const py = p[1] * H;
        svg.append(s('line', { class: 'stepline', x1: cx, y1: cy, x2: px, y2: py, opacity: chosen ? 1 : 0.35 }));
        if (st.swipe && k === 1) {
          const p0 = pts[0];
          svg.append(s('line', { x1: p0[0] * w, y1: p0[1] * H, x2: px, y2: py, stroke: 'var(--c-macro)', 'stroke-width': 3, 'marker-end': '' }));
        }
        const g = s('g', { class: 'steppt', 'data-step': `${list}:${j}:${k}` });
        g.append(s('circle', { cx: px, cy: py, r: chosen ? 10 : 8, opacity: chosen ? 1 : 0.8 }));
        const t = s('text', { x: px, y: py });
        t.textContent = String(n);
        g.append(t);
        svg.append(g);
      });
    });
  }
}

// ---------- the editor ----------

export function createEditor(app) {
  const E = {
    draft: null,
    sel: -1,
    selStep: null, // {list, j}
    undo: [],
    redo: [],
    dirty: false,
    saveTimer: 0,
    snap: true,
    labels: true,
    filter: '',
    capturing: null, // {path: [...], label}
  };

  E.load = profile => {
    E.draft = clone(profile);
    E.undo = [];
    E.redo = [];
    E.dirty = false;
    if (E.sel >= (E.draft.controls || []).length) E.sel = -1;
    E.selStep = null;
  };

  const controls = () => E.draft?.controls || [];
  E.selected = () => (E.sel >= 0 ? controls()[E.sel] : null);

  function scheduleSave() {
    E.dirty = true;
    clearTimeout(E.saveTimer);
    E.saveTimer = setTimeout(E.save, 700);
    app.renderEditChrome();
  }

  E.save = () => {
    clearTimeout(E.saveTimer);
    if (!E.dirty || !E.draft) return;
    app.ipc('profile.save', { profile: E.draft });
    E.dirty = false;
    app.renderEditChrome();
  };

  /** Change the draft: one undo step. */
  E.mutate = (fn, opts = {}) => {
    const before = JSON.stringify(E.draft);
    fn(E.draft);
    if (JSON.stringify(E.draft) === before) return;
    E.undo.push(before);
    if (E.undo.length > 150) E.undo.shift();
    E.redo = [];
    scheduleSave();
    if (!opts.quiet) app.renderEdit();
    else app.renderStage();
  };

  E.doUndo = () => {
    if (!E.undo.length) return;
    E.redo.push(JSON.stringify(E.draft));
    E.draft = JSON.parse(E.undo.pop());
    if (E.sel >= controls().length) E.sel = -1;
    E.selStep = null;
    scheduleSave();
    app.renderEdit();
  };
  E.doRedo = () => {
    if (!E.redo.length) return;
    E.undo.push(JSON.stringify(E.draft));
    E.draft = JSON.parse(E.redo.pop());
    if (E.sel >= controls().length) E.sel = -1;
    scheduleSave();
    app.renderEdit();
  };

  E.select = (i, opts = {}) => {
    E.sel = i;
    E.selStep = null;
    if (i >= 0 && !opts.keepTab) app.showEditTab('inspector');
    app.renderEdit();
  };

  E.add = (type, x = 0.5, y = 0.5) => {
    if (type === 'look' && controls().some(c => c.type === 'look')) {
      app.toast('A profile has one camera control; select it to move it', 'warn');
      E.select(controls().findIndex(c => c.type === 'look'));
      return;
    }
    E.mutate(d => {
      d.controls = d.controls || [];
      d.controls.push({ type, x: round(x, 4), y: round(y, 4), ...clone(DEFAULTS[type]) });
    });
    E.select(controls().length - 1);
    if (type !== 'joystick' && type !== 'look') E.captureKey(['key'], `${TYPES[type].title} key`);
  };

  E.remove = i => {
    if (i < 0) return;
    const name = controlName(controls()[i]);
    E.mutate(d => { d.controls.splice(i, 1); });
    E.sel = -1;
    app.renderEdit();
    app.toast(`Deleted ${name} · Ctrl+Z brings it back`, 'info');
  };

  E.duplicate = i => {
    if (i < 0) return;
    const c = controls()[i];
    if (c.type === 'look') { app.toast('A profile has only one camera control', 'warn'); return; }
    E.mutate(d => {
      const copy = clone(c);
      copy.x = round(clamp01(num(c.x, 0.5) + 0.03), 4);
      copy.y = round(clamp01(num(c.y, 0.5) + 0.03), 4);
      if (copy.key) copy.key = null;
      d.controls.push(copy);
    });
    E.select(controls().length - 1);
  };

  /** Bind a key: path is the field path inside the selected control (or ['@profile', field]). */
  E.captureKey = (path, label) => {
    E.capturing = { path, label };
    app.renderDock();
    app.capture(name => {
      const cap = E.capturing;
      E.capturing = null;
      if (name === null || name === undefined) { app.renderDock(); return; }
      const value = name === '' ? null : name;
      E.mutate(d => {
        let obj = cap.path[0] === '@profile' ? d : d.controls[E.sel];
        const p = cap.path[0] === '@profile' ? cap.path.slice(1) : cap.path;
        for (let k = 0; k < p.length - 1; k++) obj = obj[p[k]];
        obj[p[p.length - 1]] = value;
      });
      if (value) warnDuplicate(value);
    });
  };

  function warnDuplicate(key) {
    const p = E.draft;
    if ([p.look_toggle_key, p.free_cursor_key, p.lock_key].includes(key)) {
      app.toast(`${app.keyLabel(key)} is also a profile hotkey; the hotkey wins`, 'warn');
      return;
    }
    const users = controls().filter(c => boundKeys(c).includes(key));
    if (users.length > 1) app.toast(`${app.keyLabel(key)} now presses ${users.length} controls: ${users.map(controlName).join(', ')}`, 'info');
  }

  // ---------- canvas interaction ----------
  let drag = null;

  function local(e) {
    const r = app.phoneEl().getBoundingClientRect();
    return { x: e.clientX - r.left, y: e.clientY - r.top, w: r.width, h: r.height };
  }

  function snapXY(i, x, y, w, hh, free) {
    const guides = [];
    if (!E.snap || free) return { x, y, guides };
    const tol = 5;
    let bx = null;
    let by = null;
    controls().forEach((c, j) => {
      if (j === i) return;
      const ox = num(c.x, 0.5) * w;
      const oy = num(c.y, 0.5) * hh;
      if (Math.abs(ox - x * w) < tol && (bx === null || Math.abs(ox - x * w) < Math.abs(bx - x * w))) bx = ox;
      if (Math.abs(oy - y * hh) < tol && (by === null || Math.abs(oy - y * hh) < Math.abs(by - y * hh))) by = oy;
    });
    if (bx !== null) { x = bx / w; guides.push(['v', bx]); }
    if (by !== null) { y = by / hh; guides.push(['h', by]); }
    return { x, y, guides };
  }

  function drawGuides(guides, w, hh) {
    const svg = app.svg();
    svg.querySelectorAll('.guide').forEach(g => g.remove());
    for (const [k, v] of guides) {
      svg.append(k === 'v' ? s('line', { class: 'guide', x1: v, y1: 0, x2: v, y2: hh }) : s('line', { class: 'guide', x1: 0, y1: v, x2: w, y2: v }));
    }
  }

  E.pointerDown = e => {
    if (!app.isEdit() || e.button === 1) return;
    const L = local(e);
    const handle = e.target.closest?.('[data-handle]');
    const stepEl = e.target.closest?.('[data-step]');
    const ctl = e.target.closest?.('.ctl');
    if (e.button === 2) {
      e.preventDefault();
      contextMenu(e, ctl ? Number(ctl.dataset.i) : -1, L);
      return;
    }
    if (stepEl) {
      const [list, j, k] = stepEl.dataset.step.split(':');
      E.selStep = { list, j: Number(j) };
      drag = { kind: 'step', list, j: Number(j), k: Number(k), before: JSON.stringify(E.draft) };
      app.renderDock();
    } else if (handle) {
      const i = Number(handle.dataset.handle);
      drag = { kind: 'resize', i, before: JSON.stringify(E.draft) };
    } else if (ctl) {
      const i = Number(ctl.dataset.i);
      if (E.sel !== i) E.select(i);
      const c = controls()[i];
      drag = { kind: 'move', i, ox: L.x - num(c.x, 0.5) * L.w, oy: L.y - num(c.y, 0.5) * L.h, before: JSON.stringify(E.draft), moved: false };
    } else {
      if (E.sel !== -1) E.select(-1, { keepTab: true });
      return;
    }
    e.currentTarget.setPointerCapture?.(e.pointerId);
    e.preventDefault();
  };

  E.pointerMove = e => {
    if (!drag) return;
    const L = local(e);
    const c = controls()[drag.i ?? E.sel];
    if (drag.kind === 'move') {
      let x = clamp01((L.x - drag.ox) / L.w);
      let y = clamp01((L.y - drag.oy) / L.h);
      if (e.shiftKey) { x = Math.round(x * 100) / 100; y = Math.round(y * 100) / 100; }
      const sn = snapXY(drag.i, x, y, L.w, L.h, e.altKey || e.shiftKey);
      c.x = round(sn.x, 4);
      c.y = round(sn.y, 4);
      drag.moved = true;
      app.renderStage();
      drawGuides(sn.guides, L.w, L.h);
      app.updateInspectorPos?.();
    } else if (drag.kind === 'resize') {
      const unit = Math.min(L.w, L.h);
      const d = Math.hypot(L.x - num(c.x, 0.5) * L.w, L.y - num(c.y, 0.5) * L.h) / unit;
      if (c.type === 'tap') c.size = round(Math.min(0.2, Math.max(0.01, d)), 4);
      else c.radius = round(Math.min(0.45, Math.max(0.03, d)), 4);
      drag.moved = true;
      app.renderStage();
    } else if (drag.kind === 'step') {
      const st = (c[drag.list] || [])[drag.j];
      if (!st) return;
      setStepPoint(st, drag.k, clamp01(L.x / L.w), clamp01(L.y / L.h));
      drag.moved = true;
      app.renderStage();
    }
  };

  E.pointerUp = () => {
    if (!drag) return;
    const d = drag;
    drag = null;
    drawGuides([], 0, 0);
    if (d.moved && JSON.stringify(E.draft) !== d.before) {
      E.undo.push(d.before);
      E.redo = [];
      scheduleSave();
      app.renderDock();
    }
  };

  E.wheel = e => {
    if (!app.isEdit()) return;
    const ctl = e.target.closest?.('.ctl');
    if (!ctl) return;
    e.preventDefault();
    const i = Number(ctl.dataset.i);
    const c = controls()[i];
    const dir = e.deltaY < 0 ? 1 : -1;
    if (c.type === 'tap') E.mutate(d => { d.controls[i].size = round(Math.min(0.2, Math.max(0.01, num(c.size, 0.05) + dir * 0.004)), 4); }, { quiet: true });
    else if (c.type === 'joystick') E.mutate(d => { d.controls[i].radius = round(Math.min(0.45, Math.max(0.03, num(c.radius, 0.13) + dir * 0.008)), 4); }, { quiet: true });
    if (E.sel !== i) E.select(i);
  };

  E.dblclick = e => {
    const ctl = e.target.closest?.('.ctl');
    if (!ctl) return;
    const i = Number(ctl.dataset.i);
    const c = controls()[i];
    E.select(i);
    if (c.type !== 'joystick' && c.type !== 'look') E.captureKey(['key'], `${TYPES[c.type].title} key`);
  };

  function contextMenu(e, i, L) {
    const at = { x: e.clientX, y: e.clientY };
    if (i >= 0) {
      E.select(i);
      const c = controls()[i];
      popover(at, close => menuItems([
        { header: controlName(c) },
        c.type !== 'joystick' && c.type !== 'look' ? { label: 'Bind a key…', icon: 'keyboard', onClick: () => E.captureKey(['key'], 'Key') } : null,
        { label: 'Duplicate', icon: 'copy', kbd: 'Ctrl+D', onClick: () => E.duplicate(i) },
        'sep',
        { label: 'Delete', icon: 'trash', danger: true, kbd: 'Del', onClick: () => E.remove(i) },
      ].filter(Boolean), close));
      return;
    }
    const x = clamp01(L.x / L.w);
    const y = clamp01(L.y / L.h);
    popover(at, close => menuItems([
      { header: 'Add here' },
      ...Object.entries(TYPES).map(([t, m]) => ({ label: m.title, icon: m.icon, onClick: () => E.add(t, x, y) })),
    ], close));
  }

  E.key = e => {
    const ctrl = e.ctrlKey || e.metaKey;
    const k = e.key;
    if (ctrl && (k === 'z' || k === 'Z') && !e.shiftKey) { E.doUndo(); return true; }
    if (ctrl && (k === 'y' || ((k === 'z' || k === 'Z') && e.shiftKey))) { E.doRedo(); return true; }
    if (ctrl && (k === 's' || k === 'S')) { E.dirty = true; E.save(); app.toast('Saved', 'good', 1.5); return true; }
    if (ctrl && (k === 'd' || k === 'D')) { E.duplicate(E.sel); return true; }
    if (E.sel < 0) return false;
    if (k === 'Delete' || k === 'Backspace') { E.remove(E.sel); return true; }
    if (k === 'Escape') { E.select(-1, { keepTab: true }); return true; }
    const step = e.shiftKey ? 0.01 : 0.002;
    const moves = { ArrowLeft: [-step, 0], ArrowRight: [step, 0], ArrowUp: [0, -step], ArrowDown: [0, step] };
    if (moves[k]) {
      const [dx, dy] = moves[k];
      E.mutate(d => {
        const c = d.controls[E.sel];
        c.x = round(clamp01(num(c.x, 0.5) + dx), 4);
        c.y = round(clamp01(num(c.y, 0.5) + dy), 4);
      }, { quiet: true });
      app.renderDock();
      return true;
    }
    if (k === 'Enter') {
      const c = E.selected();
      if (c && c.type !== 'joystick' && c.type !== 'look') E.captureKey(['key'], 'Key');
      return true;
    }
    return false;
  };

  // ---------- dock panels ----------

  function keyField(label, path, value, opts = {}) {
    const capturing = E.capturing && JSON.stringify(E.capturing.path) === JSON.stringify(path);
    const b = h('button', { class: `keycap ${value ? '' : 'empty'} ${capturing ? 'capturing' : ''}`, title: 'Click, then press a key or mouse button (Backspace clears, Esc cancels)' },
      capturing ? 'Press a key…' : (value ? app.keyLabel(value) : (opts.none || 'Not set')));
    b.addEventListener('click', () => E.captureKey(path, label));
    return opts.bare ? b : row(label, b, opts.sub);
  }

  const setField = (field, value, quiet) => E.mutate(d => { d.controls[E.sel][field] = value; }, { quiet });

  function numberSlider(label, field, val, min, max, step, digits, sub) {
    return h('div', { class: 'stack' },
      row(label, null, sub),
      slider({ value: val, min, max, step, digits, onChange: v => setField(field, round(v, 4), true) }));
  }

  E.inspector = () => {
    const c = E.selected();
    if (!c) {
      return h('div', { class: 'fade-in' },
        h('div', { class: 'card', style: { textAlign: 'center', padding: '26px 18px' } },
          h('div', { style: { display: 'grid', placeItems: 'center', marginBottom: '10px', color: 'var(--text-3)' } }, ic('move', 30)),
          h('h3', { style: { margin: '0 0 6px', fontSize: '14px' } }, 'Select a control to edit it'),
          h('div', { class: 'note' }, 'Click a control on the phone. Right-click empty space to add one there, or use the bar above the phone.')),
        h('div', { class: 'section-label' }, 'Add a control'),
        h('div', { class: 'card' }, h('div', { class: 'list' }, Object.entries(TYPES).map(([t, m]) =>
          h('button', { class: 'li', onclick: () => E.add(t) }, h('div', { class: `tico tc-${t}` }, ic(m.icon, 15)), h('div', { class: 'main' }, h('div', { class: 'n' }, m.title), h('div', { class: 's' }, addHint(t))))))),
        shortcutsCard());
    }
    const T = TYPES[c.type];
    const head = h('div', { class: 'card' },
      h('div', { class: 'card-h' }, h('div', { class: `tico tc-${c.type}`, style: { width: '30px', height: '30px', borderRadius: '8px', display: 'grid', placeItems: 'center' } }, ic(T.icon, 16)),
        h('div', { style: { flex: 1, minWidth: 0 } }, h('div', { style: { fontWeight: 600 } }, controlName(c)), h('div', { class: 'note' }, `${T.title} · ${(num(c.x, 0) * 100).toFixed(1)}%, ${(num(c.y, 0) * 100).toFixed(1)}%`)),
        ibtn('copy', { sm: true, title: 'Duplicate (Ctrl+D)', onClick: () => E.duplicate(E.sel) }),
        ibtn('trash', { sm: true, danger: true, title: 'Delete (Del)', onClick: () => E.remove(E.sel) })),
      field('Label', labelInput(c)));
    const parts = [head];
    if (c.type === 'tap') {
      parts.push(card('Binding', 'keyboard',
        keyField('Key', ['key'], c.key),
        h('div', { class: 'stack' }, row('Mode', null), seg([['hold', 'Hold'], ['tap', 'Tap'], ['toggle', 'Toggle'], ['repeat', 'Repeat']], c.mode || 'hold', v => setField('mode', v))),
        modeNote(c.mode || 'hold')));
      if ((c.mode || 'hold') === 'repeat') {
        parts.push(card('Repeat', 'refresh',
          numberSlider('Taps per second', 'rate', num(c.rate, 15), 1, 30, 1, 0),
          numberSlider('Taps per press', 'repeat_count', num(c.repeat_count, 0), 0, 20, 1, 0, '0 = while the key is held')));
      }
      parts.push(card('Behaviour', 'sliders',
        row('Aim while held', toggle(!!c.aim_drag, v => setField('aim_drag', v)), 'Fire button: while held with mouse look on, the mouse drags this finger and aims from where the button is. Hold mode only.'),
        row('Fresh camera after', toggle(!!c.recenter_camera, v => setField('recenter_camera', v)), 'Lifts and re-lands the camera finger after this tap, so the next turn starts slow (scope buttons).'),
        numberSlider('Size', 'size', num(c.size, 0.05), 0.01, 0.2, 0.002, 3, 'Only how big it is drawn; touches land on the centre')));
    } else if (c.type === 'joystick') {
      parts.push(card('Keys', 'keyboard',
        h('div', { style: { display: 'grid', gridTemplateColumns: 'repeat(3, 1fr)', gap: '6px', justifyItems: 'center', padding: '4px 0' } },
          h('div'), keyField('Up', ['up'], c.up, { bare: true }), h('div'),
          keyField('Left', ['left'], c.left, { bare: true }), keyField('Down', ['down'], c.down, { bare: true }), keyField('Right', ['right'], c.right, { bare: true })),
        keyField('Walk key', ['modifier_key'], c.modifier_key, { sub: 'Held: the stick moves only part of the way (walk instead of run)' }),
        numberSlider('Walk distance', 'modifier_scale', num(c.modifier_scale, 0.5), 0.1, 1, 0.05, 2)));
      parts.push(card('Size', 'joystick', numberSlider('Radius', 'radius', num(c.radius, 0.13), 0.03, 0.45, 0.005, 3, 'Put the centre on the game stick and match its size')));
    } else if (c.type === 'look') {
      parts.push(card('Camera', 'camera',
        h('div', { class: 'note' }, 'Where the camera finger lands. Sensitivity and feel are in Play → Camera, where you can tune them while playing.'),
        numberSlider('Range', 'range', num(c.range, 1), 0.05, 1, 0.01, 2, '1.00 = unlimited (only the screen edge)')));
    } else if (c.type === 'android_key') {
      const sel = h('select', { class: 'input' }, (app.S.androidKeys || ['BACK', 'HOME', 'APP_SWITCH']).map(k => h('option', { value: k, selected: k === c.android_key }, k)));
      sel.addEventListener('change', () => setField('android_key', sel.value));
      parts.push(card('Binding', 'android', keyField('Key', ['key'], c.key), field('Android key', sel)));
    } else if (c.type === 'macro') {
      parts.push(card('Binding', 'keyboard',
        keyField('Key', ['key'], c.key),
        h('div', { class: 'stack' }, row('Plays', null), seg([['once', 'Once'], ['repeat', 'While held'], ['toggle', 'Toggle loop']], c.play || 'once', v => setField('play', v))),
        row('Fresh camera after', toggle(!!c.recenter_camera, v => setField('recenter_camera', v)), 'The camera finger re-lands when the macro ends (sniper scope).')));
      parts.push(stepsCard(c, 'steps', 'Steps', 'Played on key press, one after another'));
      parts.push(stepsCard(c, 'release_steps', 'On key release', 'Played when the key is let go (optional)'));
    }
    return h('div', { class: 'fade-in stack' }, parts);
  };

  function addHint(t) {
    return {
      tap: 'A key presses one spot (fire, jump, crouch …)',
      joystick: 'WASD moves a virtual stick',
      look: 'Mouse movement turns the camera',
      macro: 'One key plays several taps, waits and keys',
      android_key: 'Back, Home, volume …',
    }[t];
  }

  function modeNote(mode) {
    const t = {
      hold: 'The finger stays down while the key is held.',
      tap: 'A short tap on every press.',
      toggle: 'First press holds the finger down, the next lifts it.',
      repeat: 'Taps again and again while held (or a set number of times).',
    }[mode];
    return h('div', { class: 'note' }, t);
  }

  function labelInput(c) {
    const inp = h('input', { class: 'input', value: c.label || '', placeholder: TYPES[c.type].title, maxlength: 40 });
    inp.addEventListener('change', () => setField('label', inp.value.trim()));
    inp.addEventListener('keydown', e => { if (e.key === 'Enter') inp.blur(); });
    return inp;
  }

  function stepsCard(c, list, title, sub) {
    const steps = c[list] || [];
    const body = h('div', { class: 'stack' });
    steps.forEach((st, j) => {
      const [ico, t, s2] = describeStep(st, app.keyLabel);
      const chosen = E.selStep && E.selStep.list === list && E.selStep.j === j;
      const el = h('div', { class: `step ${chosen ? 'sel' : ''}` },
        h('div', { class: 'n' }, String(j + 1)),
        h('div', { class: 'd' }, h('div', { class: 't' }, t), s2 ? h('div', { class: 's' }, s2) : null),
        h('div', { class: 'acts' },
          ibtn('chevron', { sm: true, title: 'Move down', onClick: e => { e.stopPropagation(); moveStep(list, j, 1); } }),
          ibtn('x', { sm: true, danger: true, title: 'Remove step', onClick: e => { e.stopPropagation(); E.mutate(d => { d.controls[E.sel][list].splice(j, 1); }); E.selStep = null; } })));
      el.addEventListener('click', () => { E.selStep = chosen ? null : { list, j }; app.renderEdit(); });
      body.append(el);
      if (chosen) body.append(stepEditor(list, j, st));
    });
    if (!steps.length) body.append(h('div', { class: 'note' }, list === 'steps' ? 'No steps yet. Add a tap, then drag its point on the phone to the button.' : 'Nothing happens on release.'));
    const addBtn = btn('Add step', { icon: 'plus', sm: true, onClick: e => addStepMenu(e.currentTarget, list) });
    const acts = h('div', { class: 'btnrow' }, addBtn,
      list === 'steps' ? btn(app.S.testing ? 'Stop' : 'Test on phone', { icon: app.S.testing ? 'stop' : 'play', sm: true, kind: 'ghost', onClick: () => app.testMacro(E.sel) }) : null);
    const cd = card(title, list === 'steps' ? 'macro' : 'undo', h('div', { class: 'card-sub' }, sub), body, acts);
    return cd;
  }

  function moveStep(list, j, dir) {
    E.mutate(d => {
      const a = d.controls[E.sel][list];
      const k = j + dir;
      if (k < 0 || k >= a.length) return;
      [a[j], a[k]] = [a[k], a[j]];
    });
  }

  function addStepMenu(anchor, list) {
    const c = E.selected();
    const near = [round(clamp01(num(c.x, 0.5) + 0.06), 4), round(clamp01(num(c.y, 0.5) - 0.06), 4)];
    const add = st => {
      E.mutate(d => { d.controls[E.sel][list] = d.controls[E.sel][list] || []; d.controls[E.sel][list].push(st); });
      E.selStep = { list, j: (E.selected()[list] || []).length - 1 };
      app.renderEdit();
    };
    popover(anchor, close => menuItems([
      { label: 'Tap', sub: 'a short tap; drag its point on the phone', icon: 'hand', onClick: () => add({ tap: near }) },
      { label: 'Several taps at once', sub: 'e.g. crouch + shield', icon: 'hand', onClick: () => add({ taps: [near, [round(clamp01(near[0] + 0.06), 4), near[1]]] }) },
      { label: 'Hold', icon: 'hand', sub: 'press and hold for a time', onClick: () => add({ hold: [near[0], near[1], 0.2] }) },
      { label: 'Swipe', icon: 'swipe', onClick: () => add({ swipe: [near, [round(clamp01(near[0] + 0.1), 4), near[1]]], secs: 0.2 }) },
      { label: 'Wait', icon: 'wait', onClick: () => add({ wait: 0.05 }) },
      { label: 'Press a key', sub: 'as if another key were pressed', icon: 'keyboard', onClick: () => add({ key: null, action: 'press', secs: 0.05 }) },
      { label: 'Mouse look', sub: 'turn it on, off or toggle', icon: 'mouse', onClick: () => add({ mouse: 'toggle' }) },
    ], close), { minWidth: 260 });
  }

  function stepEditor(list, j, st) {
    const box = h('div', { class: 'step-edit' });
    const upd = fn => E.mutate(d => fn(d.controls[E.sel][list][j]));
    const numIn = (val, onSet, step = 0.01) => {
      const i = h('input', { class: 'input num', type: 'number', step, min: 0, value: val });
      i.addEventListener('change', () => { const v = parseFloat(i.value); if (Number.isFinite(v)) onSet(Math.max(0, v)); });
      return i;
    };
    if (st.wait !== undefined) box.append(field('Seconds', numIn(num(st.wait, 0), v => upd(s2 => { s2.wait = round(v, 3); }))));
    if (st.hold) box.append(field('Hold seconds', numIn(num(st.hold[2], 0.2), v => upd(s2 => { s2.hold[2] = round(v, 3); }))));
    if (st.swipe) box.append(field('Swipe seconds', numIn(Array.isArray(st.swipe[0]) ? num(st.secs, 0.2) : num(st.swipe[4], 0.2), v => upd(s2 => { if (Array.isArray(s2.swipe[0])) s2.secs = round(v, 3); else s2.swipe[4] = round(v, 3); }))));
    if (st.taps) box.append(h('div', { class: 'btnrow' }, btn('Add a point', { sm: true, icon: 'plus', onClick: () => upd(s2 => { const l = s2.taps[s2.taps.length - 1] || [0.5, 0.5]; s2.taps.push([round(clamp01(l[0] + 0.05), 4), l[1]]); }) }),
      st.taps.length > 1 ? btn('Remove last', { sm: true, kind: 'ghost', onClick: () => upd(s2 => { s2.taps.pop(); }) }) : null));
    if (st.key !== undefined) {
      box.append(row('Key', keyField('Key', [list, j, 'key'], st.key, { bare: true })));
      box.append(seg([['press', 'Press'], ['down', 'Down'], ['up', 'Up']], st.action || 'press', v => upd(s2 => { s2.action = v; })));
      if ((st.action || 'press') === 'press') box.append(field('Held for (s)', numIn(num(st.secs, 0.05), v => upd(s2 => { s2.secs = round(v, 3); }))));
    }
    if (st.mouse !== undefined) box.append(seg([['look', 'On'], ['free', 'Off'], ['toggle', 'Toggle']], st.mouse, v => upd(s2 => { s2.mouse = v; })));
    if (stepPoints(st).length) box.append(h('div', { class: 'note' }, 'Drag the numbered point(s) on the phone to place this step.'));
    return box;
  }

  function shortcutsCard() {
    const k = (keys, t) => h('div', { class: 'k' }, h('span', null, t), h('div', { class: 'keys-wrap' }, keys.map(x => h('kbd', null, x))));
    return card('Editor shortcuts', 'keyboard', h('div', { class: 'keygrid', style: { gridTemplateColumns: '1fr' } },
      k(['Drag'], 'Move (Shift: 1% grid, Alt: no snapping)'),
      k(['Wheel'], 'Resize a tap or joystick'),
      k(['Dbl-click'], 'Bind a key'),
      k(['Right-click'], 'Add here / control menu'),
      k(['Arrows'], 'Nudge (Shift ×5)'),
      k(['Ctrl', 'Z'], 'Undo'), k(['Ctrl', 'Y'], 'Redo'), k(['Ctrl', 'D'], 'Duplicate'), k(['Del'], 'Delete')));
  }

  E.controlsPanel = () => {
    const search = h('input', { class: 'input', placeholder: 'Search controls or keys…', value: E.filter });
    search.addEventListener('input', () => { E.filter = search.value; renderList(); });
    const list = h('div', { class: 'list' });
    function renderList() {
      list.replaceChildren();
      const q = E.filter.trim().toLowerCase();
      controls().forEach((c, i) => {
        const keys = boundKeys(c).map(k => app.keyLabel(k));
        const name = controlName(c);
        if (q && !(`${name} ${keys.join(' ')} ${c.type}`.toLowerCase().includes(q))) return;
        const li = h('button', { class: `li ${E.sel === i ? 'sel' : ''}` },
          h('div', { class: `tico tc-${c.type}` }, ic(TYPES[c.type]?.icon || 'tap', 14)),
          h('div', { class: 'main' }, h('div', { class: 'n' }, name), h('div', { class: 's' }, `${TYPES[c.type]?.title || c.type}${c.type === 'tap' && c.mode && c.mode !== 'hold' ? ` · ${c.mode}` : ''}${c.type === 'macro' ? ` · ${(c.steps || []).length} steps` : ''}`)),
          h('div', { class: 'keys-wrap' }, keys.length ? keys.slice(0, 4).map(k => h('kbd', null, k)) : h('span', { class: 'note' }, c.type === 'look' ? 'mouse' : 'no key')));
        li.addEventListener('click', () => E.select(i, { keepTab: true }));
        li.addEventListener('dblclick', () => E.select(i));
        list.append(li);
      });
      if (!list.children.length) list.append(h('div', { class: 'note', style: { padding: '10px' } }, 'Nothing matches.'));
    }
    renderList();
    const counts = {};
    for (const c of controls()) counts[c.type] = (counts[c.type] || 0) + 1;
    const legend = h('div', { class: 'legend' }, Object.entries(TYPES).filter(([t]) => counts[t]).map(([t, m]) => h('span', null, h('i', { style: { background: m.color } }), `${m.title} ${counts[t]}`)));
    return h('div', { class: 'fade-in stack' }, search, legend, h('div', { class: 'card', style: { padding: '6px' } }, list),
      dupKeysCard());
  };

  function dupKeysCard() {
    const by = {};
    controls().forEach(c => boundKeys(c).forEach(k => { (by[k] = by[k] || []).push(controlName(c)); }));
    const dups = Object.entries(by).filter(([, v]) => v.length > 1);
    if (!dups.length) return null;
    return h('div', { class: 'callout info' }, ic('info', 15), h('div', null, h('b', null, 'Keys on several controls'), h('div', null, dups.map(([k, v]) => `${app.keyLabel(k)}: ${v.join(', ')}`).join(' · '))));
  }

  E.profilePanel = () => {
    const d = E.draft;
    const name = h('input', { class: 'input', value: d.name || '', maxlength: 60 });
    name.addEventListener('change', () => E.mutate(p => { p.name = name.value.trim() || p.name; }));
    const pkg = h('input', { class: 'input', value: d.package || '', placeholder: app.S.packageGuess || 'e.g. com.example.shooter' });
    pkg.addEventListener('change', () => E.mutate(p => { const v = pkg.value.trim(); if (v) p.package = v; else delete p.package; }));
    const notes = h('textarea', { class: 'input' }, d.notes || '');
    notes.addEventListener('change', () => E.mutate(p => { p.notes = notes.value; }));
    const fg = app.S.state?.fg;
    return h('div', { class: 'fade-in stack' },
      card('Profile', 'layers', field('Name', name), field('Game (Android package)', pkg),
        fg && fg !== d.package ? btn(`Use the app in front: ${fg}`, { sm: true, kind: 'ghost', icon: 'phone', onClick: () => E.mutate(p => { p.package = fg; }) }) : null,
        h('div', { class: 'note' }, 'With Auto profile on, this profile opens by itself when that game comes to the front.')),
      card('Profile hotkeys', 'keyboard',
        keyField('Mouse look on/off', ['@profile', 'look_toggle_key'], d.look_toggle_key),
        keyField('Free cursor (hold)', ['@profile', 'free_cursor_key'], d.free_cursor_key),
        keyField('Mouse lock', ['@profile', 'lock_key'], d.lock_key)),
      card('Notes', 'log', notes),
      h('div', { class: 'btnrow' },
        btn('Duplicate profile', { icon: 'copy', sm: true, onClick: () => { E.save(); app.ipc('profile.duplicate'); } }),
        btn('Delete profile…', { icon: 'trash', sm: true, kind: 'danger-ghost', onClick: () => confirm('Delete this profile?', `"${d.name}" moves to profiles\\.trash, so it can be brought back by hand.`, 'Delete', () => app.ipc('profile.delete')) })));
  };

  return E;
}
