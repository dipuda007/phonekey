// PhoneKey 32 UI kit: a tiny DOM builder and the components every panel uses.
import { icon } from './icons.js';

export function h(tag, attrs, ...kids) {
  const el = document.createElement(tag);
  if (attrs) {
    for (const [k, v] of Object.entries(attrs)) {
      if (v === undefined || v === null || v === false) continue;
      if (k === 'class') el.className = v;
      else if (k === 'html') el.innerHTML = v;
      else if (k === 'style' && typeof v === 'object') Object.assign(el.style, v);
      else if (k.startsWith('on') && typeof v === 'function') el.addEventListener(k.slice(2).toLowerCase(), v);
      else if (v === true) el.setAttribute(k, '');
      else el.setAttribute(k, v);
    }
  }
  for (const kid of kids.flat(Infinity)) {
    if (kid === undefined || kid === null || kid === false) continue;
    el.append(kid instanceof Node ? kid : document.createTextNode(String(kid)));
  }
  return el;
}

export const ic = (name, size = 16, cls = '') => {
  const t = document.createElement('template');
  t.innerHTML = icon(name, size, cls);
  return t.content.firstChild;
};

export function esc(s) {
  return String(s ?? '').replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
}

export function round(v, d = 2) {
  const f = 10 ** d;
  return Math.round(v * f) / f;
}

export function fmtMs(v) {
  if (v === null || v === undefined || Number.isNaN(v)) return '--';
  return v < 10 ? `${v.toFixed(1)} ms` : `${Math.round(v)} ms`;
}

// ---------- components ----------

export function btn(label, opts = {}) {
  const { icon: ico, kind = '', onClick, title, sm, block, disabled, kbd } = opts;
  return h('button', {
    class: `btn ${kind} ${sm ? 'sm' : ''} ${block ? 'block' : ''}`,
    onclick: onClick, title, disabled,
  }, ico ? ic(ico, sm ? 14 : 15) : null, label, kbd ? h('kbd', null, kbd) : null);
}

export function ibtn(name, opts = {}) {
  const { onClick, title, on, sm, danger } = opts;
  const b = h('button', { class: `ibtn ${sm ? 'sm' : ''} ${on ? 'on' : ''} ${danger ? 'danger' : ''}`, onclick: onClick, 'aria-label': title }, ic(name, sm ? 15 : 17));
  if (title) b.dataset.tip = title;
  return b;
}

export function toggle(value, onChange, label) {
  const b = h('button', { class: 'switch', role: 'switch', 'aria-checked': String(!!value), 'aria-label': label || 'toggle' });
  b.addEventListener('click', () => {
    const v = b.getAttribute('aria-checked') !== 'true';
    b.setAttribute('aria-checked', String(v));
    onChange(v);
  });
  return b;
}

/** options: [[value, label, iconName?], ...] */
export function seg(options, value, onChange, cls = 'full') {
  const wrap = h('div', { class: `seg ${cls}`, role: 'radiogroup' });
  for (const [v, label, ico] of options) {
    const b = h('button', { 'aria-pressed': String(v === value), type: 'button' }, ico ? ic(ico, 14) : null, label);
    b.addEventListener('click', () => {
      for (const x of wrap.children) x.setAttribute('aria-pressed', 'false');
      b.setAttribute('aria-pressed', 'true');
      onChange(v);
    });
    wrap.append(b);
  }
  return wrap;
}

/** A slider with a number box. onInput fires while dragging, onChange when let go / typed. */
export function slider({ value, min, max, step = 0.01, digits = 2, onInput, onChange, unit = '' }) {
  const pct = v => `${((Math.min(max, Math.max(min, v)) - min) / (max - min)) * 100}%`;
  const range = h('input', { type: 'range', min, max, step, value });
  range.style.setProperty('--p', pct(value));
  const box = h('input', { class: 'input num', value: fmtN(value) });
  function fmtN(v) { return `${Number(v).toFixed(digits)}${unit}`; }
  range.addEventListener('input', () => {
    const v = Number(range.value);
    range.style.setProperty('--p', pct(v));
    box.value = fmtN(v);
    onInput?.(v);
  });
  range.addEventListener('change', () => onChange?.(Number(range.value)));
  range.addEventListener('pointerdown', () => {
    document.body.classList.add('dragging-slider');
    const done = () => { document.body.classList.remove('dragging-slider'); window.removeEventListener('pointerup', done, true); };
    window.addEventListener('pointerup', done, true);
  });
  range.addEventListener('wheel', e => {
    e.preventDefault();
    const v = Math.min(max, Math.max(min, Number(range.value) + (e.deltaY < 0 ? step : -step)));
    range.value = v;
    range.dispatchEvent(new Event('input'));
    onChange?.(Number(range.value));
  }, { passive: false });
  const commit = () => {
    const v = parseFloat(box.value.replace(',', '.'));
    if (Number.isFinite(v)) {
      const c = Math.min(max, Math.max(min, v));
      range.value = c;
      range.style.setProperty('--p', pct(c));
      box.value = fmtN(c);
      onInput?.(c);
      onChange?.(c);
    } else box.value = fmtN(range.value);
  };
  box.addEventListener('keydown', e => { if (e.key === 'Enter') { commit(); box.blur(); } if (e.key === 'Escape') { box.value = fmtN(range.value); box.blur(); } });
  box.addEventListener('blur', commit);
  box.addEventListener('focus', () => box.select());
  return h('div', { class: 'slider' }, range, box);
}

export function row(label, control, sub) {
  return h('div', { class: 'row' }, h('div', { class: 'lab' }, label, sub ? h('small', null, sub) : null), control);
}

export function card(title, iconName, ...body) {
  const head = title ? h('div', { class: 'card-h' }, iconName ? ic(iconName, 16) : null, h('h3', null, title)) : null;
  return h('div', { class: 'card' }, head, ...body);
}

export function field(label, control) {
  return h('div', { class: 'field' }, h('label', null, label), control);
}

// ---------- tooltips ----------
let tipEl = null;
let tipTimer = 0;
document.addEventListener('pointerover', e => {
  const t = e.target.closest?.('[data-tip]');
  clearTimeout(tipTimer);
  if (tipEl) { tipEl.remove(); tipEl = null; }
  if (!t) return;
  tipTimer = setTimeout(() => {
    if (document.body.classList.contains('pinned')) return;
    const r = t.getBoundingClientRect();
    tipEl = h('div', { class: 'tip' }, t.dataset.tip);
    document.body.append(tipEl);
    const tw = tipEl.offsetWidth;
    let x = r.left + r.width / 2 - tw / 2;
    x = Math.max(8, Math.min(window.innerWidth - tw - 8, x));
    let y = r.bottom + 8;
    if (y + 30 > window.innerHeight) y = r.top - 34;
    tipEl.style.left = `${x}px`;
    tipEl.style.top = `${y}px`;
  }, 450);
});
document.addEventListener('pointerdown', () => { clearTimeout(tipTimer); if (tipEl) { tipEl.remove(); tipEl = null; } }, true);

// ---------- overlays ----------
const layer = () => document.getElementById('layer');
const overlays = [];
let onOverlayChange = () => {};
export function setOverlayListener(f) { onOverlayChange = f; }
export function overlayOpen() { return overlays.length > 0; }

export function pushOverlay(o) { overlays.push(o); onOverlayChange(); }
export function closeTop() {
  const o = overlays.pop();
  if (o) { o.close(true); onOverlayChange(); return true; }
  return false;
}
export function closeAll() { while (overlays.length) { overlays.pop().close(true); } onOverlayChange(); }

/** A popover menu anchored to `anchor` (an element or {x, y}). items: [{label, icon, sub, onClick, danger, cur, kbd}] | 'sep' | {header} */
export function popover(anchor, build, opts = {}) {
  closeAll();
  const pop = h('div', { class: 'pop', role: 'menu' });
  const content = typeof build === 'function' ? build(close) : build;
  pop.append(...[].concat(content));
  const scrim = h('div', { style: { position: 'fixed', inset: 0 } });
  scrim.addEventListener('pointerdown', e => { e.preventDefault(); closeTop(); });
  scrim.addEventListener('contextmenu', e => { e.preventDefault(); closeTop(); });
  layer().append(scrim, pop);
  const r = anchor instanceof Element ? anchor.getBoundingClientRect() : { left: anchor.x, right: anchor.x, top: anchor.y, bottom: anchor.y, width: 0 };
  const pw = Math.max(pop.offsetWidth, opts.minWidth || 0);
  if (opts.minWidth) pop.style.minWidth = `${opts.minWidth}px`;
  let x = opts.alignRight ? r.right - pw : r.left;
  x = Math.max(8, Math.min(window.innerWidth - pw - 8, x));
  let y = r.bottom + 6;
  const ph = pop.offsetHeight;
  if (y + ph > window.innerHeight - 8) y = Math.max(8, r.top - ph - 6);
  pop.style.left = `${x}px`;
  pop.style.top = `${y}px`;
  const o = { close: () => { scrim.remove(); pop.remove(); opts.onClose?.(); } };
  function close() { const i = overlays.indexOf(o); if (i >= 0) { overlays.splice(i, 1); o.close(); onOverlayChange(); } }
  pushOverlay(o);
  pop.querySelector('input')?.focus();
  return close;
}

export function menuItems(items, close) {
  return items.map(it => {
    if (it === 'sep') return h('div', { class: 'sep' });
    if (it.header) return h('div', { class: 'hdr' }, it.header);
    const b = h('button', { class: `mi ${it.danger ? 'danger' : ''} ${it.cur ? 'cur' : ''}`, role: 'menuitem' },
      it.icon ? ic(it.icon, 15) : null,
      h('div', { class: 'grow' }, h('div', { class: 't' }, it.label), it.sub ? h('div', { class: 'sub' }, it.sub) : null),
      it.cur ? ic('check', 15) : null,
      it.kbd ? h('kbd', null, it.kbd) : null);
    b.addEventListener('click', () => { close(); it.onClick?.(); });
    return b;
  });
}

/** A modal dialog. build(close) returns the body. */
export function modal(title, build, opts = {}) {
  const scrim = h('div', { class: 'scrim' });
  const box = h('div', { class: `modal ${opts.wide ? 'wide' : ''} ${opts.cls || ''}`, role: 'dialog', 'aria-label': title });
  const o = { close: () => { scrim.remove(); box.remove(); opts.onClose?.(); } };
  function close() { const i = overlays.indexOf(o); if (i >= 0) { overlays.splice(i, 1); o.close(); onOverlayChange(); } }
  const x = ibtn('x', { onClick: close, title: 'Close (Esc)' });
  box.append(h('div', { class: 'mh' }, h('h2', null, title), x), build(close));
  scrim.addEventListener('pointerdown', close);
  layer().append(scrim, box);
  pushOverlay(o);
  setTimeout(() => box.querySelector('input,textarea')?.focus(), 30);
  return close;
}

/** Ask for a line of text. */
export function prompt(title, value, okLabel, onOk, placeholder = '') {
  modal(title, close => {
    const input = h('input', { class: 'input', value: value || '', placeholder, maxlength: 60 });
    const ok = () => { const v = input.value.trim(); if (!v) { input.focus(); return; } close(); onOk(v); };
    input.addEventListener('keydown', e => { if (e.key === 'Enter') ok(); });
    return h('div', null, input, h('div', { class: 'mf' }, btn('Cancel', { kind: 'ghost', onClick: close }), btn(okLabel, { kind: 'primary', onClick: ok })));
  });
}

export function confirm(title, text, okLabel, onOk, danger = true) {
  modal(title, close => h('div', null,
    h('p', { class: 'dim', style: { margin: 0 } }, text),
    h('div', { class: 'mf' }, btn('Cancel', { kind: 'ghost', onClick: close }), btn(okLabel, { kind: danger ? 'danger' : 'primary', onClick: () => { close(); onOk(); } }))));
}

// ---------- toasts ----------
const TOAST_ICON = { good: 'check', warn: 'alert', bad: 'alert', info: 'info' };
export function toast(text, kind = 'info', secs) {
  const box = document.getElementById('toasts');
  const t = h('div', { class: `toast ${kind}` }, ic(TOAST_ICON[kind] || 'info', 15), h('div', null, text));
  box.append(t);
  while (box.children.length > 4) box.firstChild.remove();
  const life = (secs ?? (kind === 'bad' ? 7 : kind === 'warn' ? 5 : 3)) * 1000;
  const kill = () => { t.classList.add('out'); setTimeout(() => t.remove(), 170); };
  setTimeout(kill, life);
  t.addEventListener('click', kill);
}
