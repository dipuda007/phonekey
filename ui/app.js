// PhoneKey 32 UI. Talks to the app through window.ipc.postMessage (out) and window.pk.recv (in).
// Game input never passes through this page: in Play mode the engine thread reads the keyboard and mouse itself,
// and this page only shows state and changes settings.
import { h, ic, btn, ibtn, toggle, seg, slider, row, card, popover, menuItems, modal, prompt, confirm, toast, closeTop, overlayOpen, setOverlayListener, pushOverlay, fmtMs, round } from './ui.js';
import { createEditor, drawOverlay, TYPES, controlName } from './editor.js';
import { initBlackBox, openBlackBox, bbHandlers, bbSaved } from './blackbox.js';
import { xrayPanel, xraySig } from './xray.js';
import { sessionCards, sessionSig } from './sessions.js';
import { aimTab, aimSig, mouseCard, mouseSig, mouseNow } from './aim.js';

const $ = id => document.getElementById(id);
const S = {
  version: '24', settings: {}, play: true, profiles: [], profileId: '', profile: null, labels: {}, package: null,
  state: null, health: null, shotN: 0, shotSize: null, grab: 'free', fullView: false, block: false,
  tab: 'live', etab: 'inspector', capturing: false, captureCb: null, testing: false, androidKeys: [],
  lastGeom: '', lastDockSig: '', hotkeys: {},
  xray: null, sessions: null, newsSeen: false, // v28: the X-ray message, the session reports, the "new in 28" card
};
window.__pk = S;
// page errors go to phonekey-v32.log (there is no console to see them in); from here on this hook reports them,
// not the boot guard in index.html
window.__pkUp = true;
window.addEventListener('error', e => ipc('log', { text: `${e.message} at ${e.filename}:${e.lineno}` }));
window.addEventListener('unhandledrejection', e => ipc('log', { text: `promise: ${e.reason}` }));

function ipc(op, data = {}) {
  try { window.ipc.postMessage(JSON.stringify({ op, ...data })); } catch (e) { console.warn('ipc', e); }
}

const keyLabel = k => {
  if (!k) return '';
  if (S.labels[k]) return S.labels[k];
  const m = { 'left ctrl': 'LCTRL', 'right ctrl': 'RCTRL', 'left alt': 'LALT', 'right alt': 'RALT', 'left shift': 'LSHIFT', 'right shift': 'RSHIFT', 'mouse left': 'LMB', 'mouse right': 'RMB', 'mouse middle': 'MMB', 'mouse 4': 'M4', 'mouse 5': 'M5', 'wheel up': 'WH↑', 'wheel down': 'WH↓', space: 'SPACE', 'caps lock': 'CAPS', escape: 'ESC', return: 'ENTER', tab: 'TAB', backspace: 'BKSP' };
  if (m[k]) return m[k];
  if (k.includes(' + ')) return k.split(' + ').map(keyLabel).join('+');
  return k.toUpperCase();
};

initBlackBox({ ipc });

const E = createEditor({
  S, ipc, keyLabel, toast,
  renderStage: () => renderStage(),
  renderDock: () => renderDock(true),
  renderEdit: () => { renderStage(); renderDock(true); renderEditChrome(); },
  renderEditChrome: () => renderEditChrome(),
  showEditTab: t => { if (S.etab !== t) { S.etab = t; renderDockTabs(); } },
  capture: cb => startCapture(cb),
  phoneEl: () => $('phone'),
  svg: () => $('overlay'),
  isEdit: () => !S.play,
  testMacro: i => testMacro(i),
});

// ---------------------------------------------------------------- messages from the app

const handlers = {
  init(m) {
    S.version = m.version;
    S.settings = m.settings || {};
    S.play = m.play;
    S.hotkeys = m.hotkeys || {};
    S.androidKeys = m.androidKeys || [];
    S.tab = S.settings.dock_tab || 'live';
    if (!PLAY_TABS.some(t => t[0] === S.tab)) S.tab = 'live';
    document.body.classList.toggle('dock-closed', S.settings.dock_open === false);
    $('ver').textContent = String(m.version).split('.')[0];
    document.body.classList.remove('booting');
    renderAll();
    if (!S.settings.seen_intro) setTimeout(welcome, 400);
  },
  settings(m) { S.settings = m.settings || {}; renderDock(); renderTop(); renderStatus(); },
  profiles(m) { S.profiles = m.list || []; S.profileId = m.current || S.profileId; renderTop(); },
  profile(m) {
    const switched = m.id !== S.profileId;
    S.profileId = m.id;
    S.profile = m.data;
    S.labels = m.labels || {};
    S.package = m.package;
    if (!S.play && (switched || !E.dirty)) {
      if (switched) E.sel = -1;
      E.load(m.data);
    }
    if (switched || !S.play) renderAll();
    else { renderTop(); renderStatus(); renderStage(); renderDock(); } // a live camera change: never rebuild a slider being dragged
  },
  state(m) {
    const prev = S.state;
    S.state = m;
    if (m.engine) S.testing = m.engine.testing;
    if (m.play !== S.play && !prev) S.play = m.play;
    const aspectChanged = JSON.stringify(prev?.link?.display) !== JSON.stringify(m.link?.display) || prev?.link?.state !== m.link?.state;
    renderTop();
    renderStatus();
    renderChips();
    renderFingers();
    if (aspectChanged || prev?.mirror?.showing !== m.mirror?.showing) renderStage();
    else if (S.play && JSON.stringify(prev?.engine?.held) !== JSON.stringify(m.engine?.held)) drawLayer();
    renderDock();
    updateLive();
  },
  health(m) { S.health = m.health; renderDockTabs(); if (S.play && S.tab === 'health') renderDock(true); },
  // v28: the latency X-ray (2 Hz while something changes) and the session reports
  xray(m) { S.xray = m; xrayRefresh(); },
  session(m) {
    S.sessions = { last: m.last && typeof m.last === 'object' ? m.last : null, recent: Array.isArray(m.recent) ? m.recent : [] };
    if (S.play && S.tab === 'xray') renderDock(true);
  },
  toast(m) {
    toast(m.text, m.kind);
    if (/^(Glitch watch saved|Saved the last)/.test(m.text || '')) bbSaved();
  },
  ...bbHandlers,
  hotkey(m) { if (m.key === 'f1') help(); },
  captured(m) {
    S.capturing = false;
    const cb = S.captureCb;
    S.captureCb = null;
    if (cb) cb(m.name ?? null); else renderDock(true);
  },
  shot(m) {
    S.shotN = m.n;
    const img = $('shot');
    img.onload = () => { S.shotSize = [img.naturalWidth, img.naturalHeight]; $('phone').classList.add('has-shot'); renderStage(); };
    img.onerror = () => ipc('log', { text: `screenshot ${m.n} did not load` });
    img.src = `shot.png?n=${m.n}`;
  },
  grab(m) {
    S.grab = m.grab;
    document.body.classList.toggle('pinned', m.grab === 'pinned');
    renderChips();
  },
  mode(m) { setPlayLocal(m.play); },
  fullView(m) { S.fullView = m.on; document.body.classList.toggle('full', m.on); requestAnimationFrame(renderStage); },
  testDone() { S.testing = false; renderDock(true); },
};

window.pk = {
  recv(m) {
    try { handlers[m.t]?.(m); } catch (e) { ipc('log', { text: `handler ${m.t}: ${e && e.stack || e}` }); }
  },
};

// ---------------------------------------------------------------- modes

function setPlayLocal(play) {
  if (S.play === play && document.body.classList.contains(play ? 'play' : 'edit')) return;
  S.play = play;
  if (!play && S.profile) E.load(S.profile);
  document.body.classList.toggle('play', play);
  document.body.classList.toggle('edit', !play);
  renderAll();
}

function setMode(play) {
  if (play === S.play) return;
  if (play) {
    E.save();
    if (E.draft) S.profile = JSON.parse(JSON.stringify(E.draft)); // play shows what was just edited
  }
  setPlayLocal(play);
  ipc('mode', { play });
}

// ---------------------------------------------------------------- header

function connInfo() {
  const l = S.state?.link;
  const st = l?.state || 'waiting';
  const map = {
    connected: ['good', l?.demo ? 'Demo phone' : 'Connected'],
    connecting: ['info pulse', 'Connecting…'],
    waiting: ['warn', 'No phone'],
    unauthorized: ['warn pulse', 'Allow USB debugging'],
    no_adb: ['bad', 'adb missing'],
    error: ['bad', 'Link error'],
  };
  return [st, ...(map[st] || ['warn', st])];
}

function renderTop() {
  const ms = $('modeSeg');
  ms.replaceChildren(
    modeBtn(true, 'Play', 'play'),
    modeBtn(false, 'Edit', 'edit'));
  function modeBtn(play, label, icon) {
    const b = h('button', { 'aria-pressed': String(S.play === play), 'data-tip': `${label} mode (F2)` }, ic(icon, 14), label);
    b.addEventListener('click', () => setMode(play));
    return b;
  }
  const p = S.profiles.find(x => x.id === S.profileId);
  const pname = S.profile?.name || p?.name || 'No profile';
  const pb = h('button', { class: 'profile-btn', 'data-tip': 'Switch profile' },
    ic('layers', 16),
    h('span', { class: 'pname' }, pname),
    (!S.play && E.dirty) || S.state?.dirty ? h('span', { class: 'dirty-dot', title: 'Saving…' }) : null,
    ic('chevron', 15));
  pb.addEventListener('click', () => profileMenu(pb));
  $('profileBtnWrap').replaceChildren(pb);

  const [st, cls, text] = connInfo();
  const rtt = S.state?.link?.rtt;
  // (replaceChildren turns a null into the text "null": the pill read "No phonenull" when disconnected until v28)
  $('connPill').replaceChildren(...[h('span', { class: `dot ${cls}` }), text, st === 'connected' && rtt != null ? h('span', { class: 'rtt num' }, fmtMs(rtt)) : null].filter(Boolean));
  $('connPill').onclick = () => { if (S.play) { S.tab = st === 'connected' ? 'xray' : 'live'; renderDockTabs(); renderDock(true); } };

  $('topActions').replaceChildren(
    ibtn('command', { title: 'Commands (Ctrl+K)', onClick: palette }),
    ibtn(S.fullView ? 'minimize' : 'maximize', { title: 'Full view (F11)', onClick: () => ipc('fullView') }),
    ibtn('help', { title: 'Shortcuts and help (F1)', onClick: help }),
    ibtn('panel', { title: 'Show or hide the side panel', on: S.settings.dock_open !== false, onClick: toggleDock }));
}

function toggleDock() {
  const open = S.settings.dock_open === false;
  S.settings.dock_open = open;
  ipc('set', { key: 'dock_open', value: open });
  document.body.classList.toggle('dock-closed', !open);
  renderTop();
  requestAnimationFrame(renderStage);
}

function profileMenu(anchor) {
  popover(anchor, close => {
    const search = h('input', { class: 'input search', placeholder: 'Find a profile…' });
    const list = h('div', { class: 'scroll' });
    const fill = () => {
      const q = search.value.trim().toLowerCase();
      list.replaceChildren(...menuItems(S.profiles.filter(p => !q || `${p.name} ${p.package || ''}`.toLowerCase().includes(q)).map(p => ({
        label: p.name, sub: `${p.controls} controls${p.package ? ` · ${p.package}` : ''}`, icon: 'layers', cur: p.id === S.profileId,
        onClick: () => openProfile(p.id),
      })), close));
    };
    search.addEventListener('input', fill);
    search.addEventListener('keydown', e => {
      if (e.key === 'Enter') list.querySelector('.mi')?.click();
    });
    fill();
    return [search, list, h('div', { class: 'sep' }), ...menuItems([
      { label: 'New profile…', icon: 'plus', onClick: newProfile },
      { label: 'Import a profile…', icon: 'import', sub: 'A PhoneKey .json profile, e.g. from a friend', onClick: () => ipc('profile.import') },
      { label: 'Duplicate', icon: 'copy', onClick: () => { E.save(); ipc('profile.duplicate'); } },
      { label: 'Rename…', icon: 'rename', onClick: renameProfile },
      { label: 'Open profiles folder', icon: 'folder', onClick: () => ipc('openFolder') },
      'sep',
      { label: 'Delete…', icon: 'trash', danger: true, onClick: deleteProfile },
    ], close)];
  }, { minWidth: 320 });
}

function openProfile(id) {
  if (!S.play) E.save();
  ipc('profile.open', { id });
}
function newProfile() { prompt('New profile', '', 'Create', name => ipc('profile.new', { name }), 'Game name'); }
function renameProfile() { prompt('Rename profile', S.profile?.name, 'Rename', name => { if (!S.play) { E.mutate(d => { d.name = name; }); E.save(); } ipc('profile.rename', { name }); }); }
function deleteProfile() {
  confirm('Delete this profile?', `"${S.profile?.name}" moves to profiles\\.trash, so you can bring it back by hand.`, 'Delete', () => ipc('profile.delete'));
}

// ---------------------------------------------------------------- stage

function aspect() {
  const d = S.state?.link?.display;
  if (S.state?.link?.state === 'connected' && d && d[0] > 0 && d[1] > 0) return [d[0], d[1]];
  if (S.shotSize) return S.shotSize;
  const a = S.profile?.aspect;
  if (Array.isArray(a) && a[0] > 0 && a[1] > 0) return a;
  return [2400, 1080];
}

function connected() { return S.state?.link?.state === 'connected'; }

function renderStage() {
  const stage = $('stage');
  const sr = stage.getBoundingClientRect();
  const phone = $('phone');
  const showPhone = !S.play || connected();
  phone.hidden = !showPhone;
  renderEmpty(!showPhone);
  $('editToolbar').hidden = S.play;
  if (!S.play) renderEditChrome();
  let geom = null;
  if (showPhone && sr.width > 50 && sr.height > 50) {
    const [aw, ah] = aspect();
    const full = S.fullView;
    const top = full ? 8 : (S.play ? 22 : 72);
    const bottom = full ? 8 : 58;
    const side = full ? 8 : 26;
    const availW = sr.width - side * 2;
    const availH = sr.height - top - bottom;
    let w = availW;
    let hh = w * ah / aw;
    if (hh > availH) { hh = availH; w = hh * aw / ah; }
    w = Math.max(40, Math.round(w));
    hh = Math.max(30, Math.round(hh));
    const x = Math.round(side + (availW - w) / 2);
    const y = Math.round(top + (availH - hh) / 2);
    Object.assign(phone.style, { left: `${x}px`, top: `${y}px`, width: `${w}px`, height: `${hh}px` });
    geom = [sr.left + x, sr.top + y, w, hh];
  }
  const g = JSON.stringify([geom, devicePixelRatio]);
  if (g !== S.lastGeom) {
    S.lastGeom = g;
    ipc('geometry', { phone: geom, dpr: devicePixelRatio });
  }
  phone.classList.toggle('has-shot', !!S.shotSize);
  let noshot = phone.querySelector('.noshot');
  if (!S.shotSize && !noshot) phone.append(noshot = h('div', { class: 'noshot' }, 'No screenshot yet: connect the phone, then F5'));
  if (S.shotSize && noshot) { noshot.remove(); noshot = null; }
  if (noshot && noshot.nextSibling !== $('phoneVeil')) phone.insertBefore(noshot, $('phoneVeil'));
  drawLayer();
  renderFingers();
  renderChips();
}

function drawLayer() {
  const phone = $('phone');
  if (phone.hidden) return;
  const w = phone.clientWidth;
  const hh = phone.clientHeight;
  const profile = S.play ? S.profile : E.draft;
  drawOverlay($('overlay'), {
    profile, w, h: hh, edit: !S.play, sel: S.play ? -1 : E.sel, selStep: E.selStep, keyLabel, showLabels: E.labels,
    held: new Set(S.play ? (S.state?.engine?.held || []) : []),
  });
}

function renderFingers() {
  const box = $('fingers');
  const f = S.play && !S.state?.mirror?.showing ? (S.state?.engine?.fingers || []) : [];
  while (box.children.length > f.length) box.lastChild.remove();
  while (box.children.length < f.length) box.append(h('div', { class: 'finger' }));
  f.forEach(([x, y, owner], i) => {
    const el = box.children[i];
    el.style.left = `${x * 100}%`;
    el.style.top = `${y * 100}%`;
    const look = S.profile?.controls?.find(c => c.type === 'look');
    el.className = `finger ${owner === 'cursor' ? 'cursor' : ''} ${look && owner === controlName(look) ? 'look' : ''}`;
  });
}

function renderEmpty(show) {
  const box = $('empty');
  if (!show) { box.replaceChildren(); return; }
  const l = S.state?.link || {};
  const st = l.state || 'waiting';
  const other = l.otherAdb || [];
  let icon = 'usb';
  let title = 'Connect your phone';
  let text = 'PhoneKey drives the phone over USB. It finds it by itself as soon as it shows up.';
  let steps = [
    ['Plug the phone in with a ', h('b', null, 'USB cable'), '.'],
    ['On the phone: Settings → Developer options → turn on ', h('b', null, 'USB debugging'), ' (on Xiaomi also "USB debugging (Security settings)").'],
    ['Keep the phone ', h('b', null, 'unlocked'), ' and tap ', h('b', null, 'Allow'), ' if it asks.'],
  ];
  let extra = null;
  if (st === 'unauthorized') {
    icon = 'phone';
    title = 'Allow USB debugging on the phone';
    text = 'The phone is plugged in but has not said yes yet.';
    steps = [['Unlock the phone.'], ['Tap ', h('b', null, 'Allow'), ' in the "Allow USB debugging?" dialog. Tick "Always allow from this computer".'], ['No dialog? Unplug and plug the cable in again.']];
  } else if (st === 'connecting') {
    icon = 'link';
    title = 'Connecting…';
    text = l.status || 'Starting PhoneKey on the phone.';
    steps = [];
    extra = h('div', { class: 'spinner' });
  } else if (st === 'no_adb') {
    icon = 'alert';
    title = 'adb is missing';
    text = 'PhoneKey needs Android platform tools (adb) in tools\\platform-tools.';
    steps = [['Run ', h('b', null, 'setup.bat'), ' in the PhoneKey folder once (it downloads adb), then restart PhoneKey.']];
  } else if (st === 'error') {
    icon = 'alert';
    title = 'The phone link stopped';
    text = l.status || 'PhoneKey keeps trying again by itself.';
  }
  box.replaceChildren(h('div', { class: 'empty-card fade-in' },
    h('div', { class: 'big-ic' }, extra || ic(icon, 26)),
    h('h2', null, title),
    h('p', null, text),
    steps.length ? h('ol', { class: 'steps' }, steps.map(s => h('li', null, h('div', null, ...s)))) : null,
    other.length ? h('div', { class: 'callout warn', style: { marginBottom: '14px' } }, ic('alert', 15), h('div', null,
      h('b', null, 'Another adb is running'), h('div', null, `${other.map(o => o.name).join(', ')} holds the phone. Stop it so PhoneKey can connect.`),
      h('div', { style: { marginTop: '8px' } }, btn('Stop the other adb', { sm: true, kind: 'danger-ghost', onClick: () => ipc('stopOtherAdb') })))) : null,
    h('div', { class: 'btnrow' },
      btn('Edit the layout meanwhile', { icon: 'edit', onClick: () => setMode(false), kbd: 'F2' }),
      btn('Open the log', { icon: 'log', kind: 'ghost', onClick: () => ipc('openLog') }))));
}

function renderChips() {
  const box = $('stageChips');
  if (!S.play || S.fullView) { box.replaceChildren(); return; }
  const e = S.state?.engine || {};
  const p = S.profile || {};
  const chips = [];
  if (e.recording) chips.push(h('span', { class: 'schip rec' }, ic('record', 12), 'Recording · F9 stops'));
  if (e.enabled === false) chips.push(h('span', { class: 'schip warn' }, ic('pause', 13), 'Mapping paused · F8'));
  chips.push(h('span', { class: `schip ${e.look ? 'on' : ''}` }, ic('mouse', 14), e.look ? (e.freeHold ? 'Free cursor' : 'Mouse look') : 'Mouse look off', h('kbd', null, keyLabel(p.look_toggle_key) || '--')));
  chips.push(h('span', { class: `schip ${e.lock ? 'on' : ''}` }, ic(e.lock ? 'lock' : 'unlock', 14), e.lock ? 'Mouse locked' : 'Mouse free', h('kbd', null, keyLabel(p.lock_key) || '--')));
  if (connected()) {
    const m = S.state?.mirror || {};
    if (S.settings.mirror !== false) chips.push(h('span', { class: `schip ${m.showing ? 'on' : ''}` }, ic('monitor', 14), m.showing ? `Mirror ${m.fps ?? '--'} fps` : `Mirror ${m.state || 'off'}`, h('kbd', null, 'F7')));
  }
  if (e.cursorOn) chips.push(h('span', { class: 'schip on' }, ic('hand', 14), 'Phone cursor · click taps'));
  box.replaceChildren(...chips);
}

function renderEditChrome() {
  const bar = $('editToolbar');
  if (S.play) { bar.hidden = true; return; }
  bar.hidden = false;
  const add = (t, m) => {
    const b = h('button', { class: 'tbtn', 'data-tip': `Add ${m.title}` }, h('span', { class: 'sw', style: { background: m.color } }), m.title);
    b.addEventListener('click', () => E.add(t));
    return b;
  };
  const tb = (name, title, on, fn, disabled) => {
    const b = h('button', { class: `tbtn ${on ? 'on' : ''}`, 'data-tip': title, disabled }, ic(name, 16));
    b.addEventListener('click', fn);
    return b;
  };
  bar.replaceChildren(
    ...Object.entries(TYPES).map(([t, m]) => add(t, m)),
    h('div', { class: 'sep' }),
    tb('undo', 'Undo (Ctrl+Z)', false, E.doUndo, !E.undo.length),
    tb('redo', 'Redo (Ctrl+Y)', false, E.doRedo, !E.redo.length),
    h('div', { class: 'sep' }),
    tb('magnet', 'Snap to other controls', E.snap, () => { E.snap = !E.snap; renderEditChrome(); }),
    tb('rename', 'Show labels', E.labels, () => { E.labels = !E.labels; renderEditChrome(); drawLayer(); }),
    tb('image', 'New screenshot from the phone (F5)', false, () => ipc('screenshot')),
    h('div', { class: 'sep' }),
    h('span', { class: 'savestate' }, E.dirty ? h('span', { class: 'dirty-dot' }) : ic('check', 14), E.dirty ? 'Saving…' : 'Saved'));
}

// stage pointer events (editor)
const ov = $('overlay');
ov.addEventListener('pointerdown', e => E.pointerDown(e));
ov.addEventListener('pointermove', e => E.pointerMove(e));
ov.addEventListener('pointerup', e => E.pointerUp(e));
ov.addEventListener('pointercancel', e => E.pointerUp(e));
ov.addEventListener('wheel', e => E.wheel(e), { passive: false });
ov.addEventListener('dblclick', e => E.dblclick(e));
ov.addEventListener('contextmenu', e => e.preventDefault());
$('phone').addEventListener('pointerdown', e => { if (!S.play && e.target === $('phoneVeil')) E.pointerDown(e); });
$('stage').addEventListener('contextmenu', e => e.preventDefault());

// ---------------------------------------------------------------- dock

const PLAY_TABS = [['live', 'Live', 'zap'], ['aim', 'Aim', 'target'], ['camera', 'Camera', 'camera'], ['mirror', 'Screen', 'monitor'], ['touch', 'Phone', 'phone'], ['xray', 'X-ray', 'gantt'], ['health', 'Health', 'pulse']];
const EDIT_TABS = [['inspector', 'Inspector', 'sliders'], ['controls', 'Controls', 'layers'], ['profile', 'Profile', 'settings']];

function renderDockTabs() {
  const tabs = S.play ? PLAY_TABS : EDIT_TABS;
  const cur = S.play ? S.tab : S.etab;
  const warn = (S.health?.warnings || []).length > 0;
  $('dockTabs').replaceChildren(...tabs.map(([id, label, icon]) => {
    const b = h('button', { class: 'tab', role: 'tab', 'aria-selected': String(id === cur) }, ic(icon, 17), label, id === 'health' && warn ? h('span', { class: 'badge' }) : null);
    b.addEventListener('click', () => {
      if (S.play) { S.tab = id; ipc('set', { key: 'dock_tab', value: id }); } else S.etab = id;
      renderDockTabs();
      renderDock(true);
      $('dockBody').scrollTop = 0;
    });
    return b;
  }));
}

function lookControl() { return S.profile?.controls?.find(c => c.type === 'look') || null; }

function dockSig() {
  const st = S.state || {};
  const e = st.engine || {};
  const l = st.link || {};
  if (!S.play) return `edit:${S.etab}:${S.testing}`;
  const base = `${S.tab}|${S.profileId}|${S.capturing}|${newsSeen()}`;
  switch (S.tab) {
    // the X-ray numbers are patched in place (xrayRefresh); only its shape and the cards around it rebuild the tab
    case 'xray': return `${base}|${xraySig(S.xray, connected())}|${sessionSig(S.sessions)}|${S.settings.frame_stats}|${S.settings.session_reports}|${l.demo}|${S.profiles.length}`;
    case 'live': return `${base}|${e.look}|${e.captured}|${e.lock}|${e.enabled}|${e.recording}|${l.state}|${l.device}|${st.fg}|${S.settings.record_camera}|${S.settings.blackbox_key}|${S.settings.auto_blackbox}|${S.profile?.look_toggle_key}|${(e.held || []).join(',')}|${l.demo}`;
    case 'aim': return `${base}|${aimSig(S)}`;
    case 'camera': return `${base}|${JSON.stringify(lookControl())}|${mouseSig(S)}|${S.settings.look_recenter_ms}|${S.settings.steady_sens}`;
    case 'mirror': return `${base}|${JSON.stringify(Object.entries(S.settings).filter(([k]) => k.startsWith('mirror')))}|${st.mirror?.state}|${st.mirror?.error}|${l.state}|${st.mirror?.decoder}`;
    case 'touch': return `${base}|${S.settings.touch_engine}|${l.touchEngine}|${l.state}|${S.settings.touch_timing}|${S.settings.key_smoothing}|${S.settings.fast_display}|${S.settings.instant_delivery}|${S.settings.even_turns}|${S.settings.phone_buffer_ms}|${S.settings.touch_backdate_ms}|${S.settings.touch_min_gap_ms}|${S.settings.auto_profile}|${JSON.stringify(S.settings.package_profiles)}|${st.fg}|${S.profile?.look_toggle_key}|${S.profile?.free_cursor_key}|${S.profile?.lock_key}|${S.profiles.length}|${S.settings.phone_hud}|${S.settings.hud_key}|${S.settings.hud_corner}|${S.settings.hud_scale}|${S.settings.auto_buffer}|${S.settings.adb_boost}|${S.settings.adb_burst_mode}|${S.settings.smooth_mouse}|${S.settings.wide_relands}|${S.settings.keymap_overlay}|${S.settings.keymap_opacity}|${S.settings.keymap_scale}|${S.settings.keymap_key}|${S.shotN}`;
    case 'health': return `${base}|${JSON.stringify(S.health)}|${(l.otherAdb || []).length}`;
    default: return base;
  }
}

function renderDock(force) {
  const body = $('dockBody');
  const sig = dockSig();
  if (!force && sig === S.lastDockSig) return;
  if (!force) {
    const a = document.activeElement;
    if (document.body.classList.contains('dragging-slider') || (a && body.contains(a) && (a.tagName === 'INPUT' || a.tagName === 'TEXTAREA' || a.tagName === 'SELECT'))) return;
  }
  S.lastDockSig = sig;
  const scroll = body.scrollTop;
  let content;
  if (S.play && S.tab !== 'xray') xrayView = null;
  try {
    if (S.play) content = ({ live: liveTab, aim: () => aimTab({ S, setSetting, rerender: () => renderDock(true) }), xray: xrayTab, camera: cameraTab, mirror: mirrorTab, touch: touchTab, health: healthTab }[S.tab] || liveTab)();
    else content = ({ inspector: E.inspector, controls: E.controlsPanel, profile: E.profilePanel }[S.etab] || E.inspector)();
    if (S.play && !newsSeen()) content.prepend(newsCard());
  } catch (err) {
    console.error(err);
    ipc('log', { text: `dock ${S.play ? S.tab : S.etab}: ${err && err.stack || err}` });
    content = h('div', { class: 'callout warn' }, String(err));
  }
  body.replaceChildren(content);
  body.scrollTop = scroll;
  updateLive();
}

// v28: the X-ray tab's live panel. A message of the same shape only patches its numbers and bars (2 Hz); a new
// shape (stages, connection) rebuilds the tab through the dock signature.
let xrayView = null;
function xrayRefresh() {
  if (!S.play || S.tab !== 'xray') return;
  if (dockSig() !== S.lastDockSig) renderDock();
  if (dockSig() === S.lastDockSig) xrayView?.xrUpdate?.(S.xray);
}

const LIVE = {
  rtt: () => fmtMs(S.state?.link?.rtt),
  buffer: () => { const l = S.state?.link; return l?.buffer == null ? '--' : `${fmtMs(l.buffer)} (max ${fmtMs(l.bufferMax)})`; },
  bufNow: () => { const l = S.state?.link; return l?.state === 'connected' && l.buffer != null ? `now ${fmtMs(l.buffer)}` : ''; },
  late: () => { const l = S.state?.link; if (!l || !l.touches) return '--'; return `${((l.late / l.touches) * 100).toFixed(1)}% of ${l.touches.toLocaleString()}`; },
  fps: () => { const m = S.state?.mirror; if (!m) return '--'; return m.showing ? `${m.fps ?? '--'} fps · ${m.decoder || '…'}` : (m.state || 'off'); },
  fingers: () => String(S.state?.engine?.fingers?.length ?? 0),
  mouseHz: () => mouseNow(S),
};
function updateLive() {
  for (const el of document.querySelectorAll('[data-live]')) {
    const f = LIVE[el.dataset.live];
    if (f) { const v = f(); if (el.textContent !== v) el.textContent = v; }
  }
}
const live = (k, cls = '') => h('span', { 'data-live': k, class: `num ${cls}` }, LIVE[k]?.() ?? '');
const liveNum = live; // for code where a local `live` hides this one

function setSetting(key, value) {
  S.settings[key] = value;
  ipc('set', { key, value });
}

// the "that felt wrong" key (setting blackbox_key; the profile may take it for a control, then it does nothing here)
function blackboxKey() { return keyLabel(S.settings.blackbox_key || 'f10') || 'F10'; }

function patchLook(patch) {
  const look = lookControl();
  if (look) Object.assign(look, patch);
  ipc('profile.look', { patch });
}

// ---- Live
function liveTab() {
  const e = S.state?.engine || {};
  const l = S.state?.link || {};
  const p = S.profile || {};
  const lookKey = keyLabel(p.look_toggle_key) || '--';
  const hero = h('button', { class: `hero ${e.look ? 'on' : ''}` },
    h('div', { class: 'hero-ic' }, ic('mouse', 22)),
    h('div', { style: { flex: 1 } },
      h('div', { class: 't1' }, e.look ? (e.captured ? 'Mouse look is on' : 'Mouse look on · cursor free') : 'Mouse look is off'),
      h('div', { class: 't2' }, e.look ? 'The mouse turns the camera. Press the key again to get the cursor back.' : 'Press the key in the game, or click here, to aim with the mouse.')),
    h('kbd', { style: { height: '26px', fontSize: '12px', padding: '0 8px' } }, lookKey));
  hero.addEventListener('click', () => ipc('look'));
  const lockRow = row(h('span', null, 'Mouse lock ', h('kbd', null, keyLabel(p.lock_key) || '--')), toggle(e.lock, v => ipc('lock', { on: v })), 'Keeps the mouse in PhoneKey while you play');
  const mapRow = row(h('span', null, 'Mapping ', h('kbd', null, 'F8')), toggle(e.enabled !== false, v => ipc('enabled', { on: v })), 'Off: keys and mouse do nothing on the phone');
  const conn = connected()
    ? card('Phone', 'phone',
      h('div', { class: 'kv' },
        h('div', null, 'Device'), h('div', null, l.device || '--'),
        h('div', null, 'Screen'), h('div', null, l.display ? `${l.display[0]} × ${l.display[1]}` : '--'),
        h('div', null, 'Round trip'), h('div', null, live('rtt')),
        h('div', null, 'Phone buffer'), h('div', null, live('buffer')),
        h('div', null, 'Late touches'), h('div', null, live('late')),
        h('div', null, 'In front'), h('div', null, S.state?.fgName || '--')),
      btn('Screenshot', { icon: 'image', sm: true, kind: 'ghost', kbd: 'F5', onClick: () => ipc('screenshot') }))
    : card('Phone', 'phone', h('div', { class: 'row' }, h('span', { class: `dot ${connInfo()[1]}` }), h('div', { class: 'lab' }, connInfo()[2], h('small', null, l.status || 'Plug the phone in with USB'))));
  const held = e.held || [];
  const input = card('Live input', 'keyboard',
    h('div', { class: 'keys-wrap', style: { minHeight: '22px' } }, held.length ? held.map(k => h('kbd', null, keyLabel(k))) : h('span', { class: 'note' }, 'Keys you hold show up here')),
    h('div', { class: 'kv' }, h('div', null, 'Fingers on the phone'), h('div', null, live('fingers'))));
  const rec = card('Macro recorder', 'record',
    h('div', { class: 'note' }, 'Records the touches you make while playing and saves them as a macro you can give a key.'),
    row('Record camera moves too', toggle(!!S.settings.record_camera, v => setSetting('record_camera', v))),
    btn(e.recording ? 'Stop recording' : 'Start recording', { icon: e.recording ? 'stop' : 'record', kind: e.recording ? 'danger' : '', kbd: 'F9', block: true, onClick: () => ipc('record') }));
  const bbKey = blackboxKey();
  const bb = card('Black box', 'alert',
    h('div', { class: 'note' }, 'PhoneKey keeps the last 15 seconds of play: your keys and mouse, every touch it sent and the phone link. Press ', h('kbd', null, bbKey), ' in the game right after something felt wrong and it is saved in the blackbox folder.'),
    row('Glitch watch', toggle(S.settings.auto_blackbox === true, v => setSetting('auto_blackbox', v)), `Double-tapping ${lookKey} (the quick way to reset the camera) also saves the last 16 seconds by itself`),
    h('div', { class: 'btnrow' },
      btn('Save the last 15 seconds', { icon: 'save', sm: true, kind: 'ghost', kbd: bbKey, onClick: () => ipc('blackbox') }),
      btn('Open the viewer', { icon: 'eye', sm: true, kind: 'ghost', onClick: openBlackBox })));
  return h('div', { class: 'fade-in stack' }, hero, h('div', { class: 'card' }, lockRow, mapRow), conn, input, rec, bb);
}

// ---- X-ray (v28): the mouse-to-screen chain, the session reports
function xrayTab() {
  xrayView = xrayPanel({ S, ipc, setSetting, toast, connected: connected() });
  const measuring = card('Measuring', 'gauge',
    row('Game frame stats', toggle(S.settings.frame_stats !== false, v => setSetting('frame_stats', v)), 'The phone reads the game\'s frame times twice a second, for the X-ray and the session report. Off: the game and screen stages are estimated'),
    h('div', { class: 'note' }, 'Solid bars are measured; hatched bars are estimated from your settings and known rates. PhoneKey\'s own part on the PC is timed on every mouse move.'));
  return h('div', { class: 'fade-in stack' }, xrayView, ...sessionCards({ S, ipc, setSetting, rerender: () => renderDock(true), profileName }), measuring);
}
function profileName(id) { return id ? S.profiles.find(p => p.id === id)?.name || String(id) : ''; }

// "New in PhoneKey 32", a card at the top of the dock until dismissed (seen_v32; the welcome has the long version)
function newsSeen() {
  if (S.newsSeen || S.settings.seen_v32 === true) return true;
  try { return localStorage.getItem('pk32.news.v32') === '1'; } catch (e) { return false; }
}
function markNewsSeen() {
  if (S.newsSeen) return;
  S.newsSeen = true;
  try { localStorage.setItem('pk32.news.v32', '1'); } catch (e) { /* the setting below keeps it */ }
  if ('seen_v32' in S.settings) setSetting('seen_v32', true);
}
function newsCard() {
  const item = (icon, t, d) => h('div', { class: 'news-i' }, h('span', { class: 'news-ic' }, ic(icon, 14)), h('div', null, h('b', null, t), ' ', d));
  return h('div', { class: 'card news' },
    h('div', { class: 'card-h' }, ic('sparkle', 16), h('h3', null, 'New in PhoneKey 32'), ibtn('x', { sm: true, title: 'Got it, hide this', onClick: () => { markNewsSeen(); renderDock(true); } })),
    h('div', { class: 'news-list' },
      item('target', 'Crosshair designer.', 'Nine shapes, any colour, size, thickness, gap, outline and opacity, with a live preview. Aim tab.'),
      item('mouse', 'Your cursor, your way.', 'Show the cursor on the phone or not; arrow, dot or ring in any colour and size. Aim tab.'),
      item('gauge', 'Mouse rate.', 'Camera updates from 250 Hz up to the fastest your mouse reports, or Max. Camera tab.'),
      item('keyboard', 'Key hints.', `Each key's name on its button, right on the phone (${keymapKey()}). Phone tab.`)),
    h('div', { class: 'btnrow' },
      S.tab !== 'aim' ? btn('Design your crosshair', { icon: 'target', sm: true, kind: 'primary', onClick: () => goTab('aim') }) : null,
      btn('More', { sm: true, kind: 'ghost', onClick: () => welcome(true) })));
}
function goTab(id) {
  if (!S.play) setMode(true);
  S.tab = id;
  ipc('set', { key: 'dock_tab', value: id });
  renderDockTabs();
  renderDock(true);
  $('dockBody').scrollTop = 0;
}

// v28: the phone HUD card (Phone tab): on / off, its hotkey, where it sits (a little landscape phone you click on)
// and its size. The pill in the preview is a mock-up of the two lines the phone draws.
const HUD_CORNERS = [['top-left', 'Top left'], ['top-center', 'Top center'], ['top-right', 'Top right'], ['bottom-left', 'Bottom left'], ['bottom-right', 'Bottom right']];
function hudKey() { return keyLabel(S.settings.hud_key || 'f3') || 'F3'; }
// "My setup" (presets\my_setup.json: all settings + a copy of the profile), saved and restored in one click
function defaultSetupCard() {
  return card('My setup', 'save',
    h('div', { class: 'note' },
      'Save keeps every setting and this profile\'s controls as "My setup". Restore puts them all back (the current profile file is kept in backups first).'),
    h('div', { class: 'btnrow' },
      btn('Save as my setup', { icon: 'save', sm: true, kind: 'primary', onClick: () => confirm('Save the current setup?',
        'This replaces "My setup" with your settings and controls as they are now.', 'Save', () => ipc('saveDefault'), false) }),
      btn('Restore', { icon: 'undo', sm: true, kind: 'ghost', onClick: () => confirm('Restore "My setup"?',
        'Every setting and the controls go back to how they were saved.', 'Restore', () => ipc('restoreDefault'), false) })));
}

function hudCard() {
  const on = S.settings.phone_hud === true;
  let corner = HUD_CORNERS.some(c => c[0] === S.settings.hud_corner) ? S.settings.hud_corner : 'top-center';
  const scale = Math.min(2, Math.max(0.5, Number(S.settings.hud_scale ?? 1) || 1));
  const v = t => h('b', null, t);
  const pill = h('div', { class: 'hud-pill', 'aria-hidden': 'true' },
    h('div', null, v('60'), ' fps · ', v('16.6'), ' ms · ', v('120'), ' Hz · queue ', v('19'), ' ms'),
    h('div', null, 'USB ', v('1.3'), ' ms · late ', v('0.4%'), ' · total ≈ ', h('b', { class: 'w' }, '58'), ' ms'));
  const where = h('b', null);
  const screen = h('div', { class: 'hud-screen' }, h('i', { class: 'hud-cam' }));
  if (S.shotN > 0 && S.shotSize && S.shotSize[0] > S.shotSize[1]) screen.style.backgroundImage = `url(shot.png?n=${S.shotN})`;
  const spots = HUD_CORNERS.map(([c, label]) => {
    const b = h('button', { class: 'hud-spot', 'data-c': c, 'aria-label': `HUD at the ${label.toLowerCase()}`, 'data-tip': label });
    b.addEventListener('click', () => { corner = c; place(); setSetting('hud_corner', c); });
    return b;
  });
  function place() {
    for (const b of spots) {
      const here = b.dataset.c === corner;
      b.setAttribute('aria-pressed', String(here));
      if (here) b.append(pill);
    }
    where.textContent = HUD_CORNERS.find(c => c[0] === corner)[1];
  }
  screen.append(...spots);
  const phone = h('div', { class: `hud-phone ${on ? 'on' : ''}` }, screen);
  phone.style.setProperty('--hs', String(scale));
  place();
  const capturing = S.capturing && S.capField === 'hud_key';
  const keyBtn = h('button', { class: `keycap ${capturing ? 'capturing' : ''}` }, capturing ? 'Press a key…' : hudKey());
  keyBtn.addEventListener('click', () => {
    S.capField = 'hud_key';
    startCapture(name => {
      S.capField = null;
      if (name === '') setSetting('hud_key', 'f3'); // Backspace / Delete: back to the default
      else if (name) setSetting('hud_key', name);
      renderDock(true);
    });
  });
  return card('Performance HUD', 'gauge',
    row(h('span', null, 'Show it on the phone ', h('kbd', null, hudKey())), toggle(on, x => { phone.classList.toggle('on', x); setSetting('phone_hud', x); }), 'Frame rate, frame time, refresh rate and delay in a small pill over the game. Not touchable, updates twice a second'),
    row('Hotkey', keyBtn, 'Click it, then press a key (Backspace: back to F3)'),
    h('div', { class: 'hud-head' }, h('span', { class: 'section-label' }, 'Where'), h('span', { class: 'hud-where' }, where, ' · click a spot to move it')),
    phone,
    row('Size', null),
    slider({ value: scale, min: 0.5, max: 2, step: 0.05, digits: 2, unit: '×', onInput: x => phone.style.setProperty('--hs', String(x)), onChange: x => setSetting('hud_scale', round(x, 2)) }));
}

// key hints on the phone: each key's name on its button (server KeymapPainter: slate keycaps with a cyan base line)
function keymapKey() { return keyLabel(S.settings.keymap_key || 'f4') || 'F4'; }
function keymapCard() {
  const on = S.settings.keymap_overlay !== false;
  const opacity = Math.min(100, Math.max(0, Number(S.settings.keymap_opacity ?? 60)));
  const scale = Math.min(2.5, Math.max(0.5, Number(S.settings.keymap_scale ?? 1) || 1));
  const cap = t => h('span', { class: 'kh-cap' + (t.length === 1 ? ' one' : '') }, t);
  const preview = h('div', { class: 'kh-preview', 'aria-hidden': 'true' }, cap('F'), cap('TAB'), cap('LCTRL'), cap('RMB'), h('span', { class: 'kh-ring' }, cap('W')));
  preview.style.setProperty('--khs', String(scale));
  preview.style.opacity = String(opacity / 100);
  const capturing = S.capturing && S.capField === 'keymap_key';
  const keyBtn = h('button', { class: `keycap ${capturing ? 'capturing' : ''}` }, capturing ? 'Press a key…' : keymapKey());
  keyBtn.addEventListener('click', () => {
    S.capField = 'keymap_key';
    startCapture(name => {
      S.capField = null;
      if (name === '') setSetting('keymap_key', 'f4');
      else if (name) setSetting('keymap_key', name);
      renderDock(true);
    });
  });
  return card('Key hints', 'keyboard',
    row(h('span', null, 'Show them on the phone ', h('kbd', null, keymapKey())), toggle(on, x => setSetting('keymap_overlay', x)), "Each key's name on its button and a ring around the joystick, so you learn a layout in one match. Not touchable; redrawn only when the controls change"),
    row('Hotkey', keyBtn, 'Click it, then press a key (Backspace: back to F4)'),
    preview,
    row('Opacity', null),
    slider({ value: opacity, min: 0, max: 100, step: 1, digits: 0, unit: '%', onInput: x => { preview.style.opacity = String(x / 100); }, onChange: x => setSetting('keymap_opacity', Math.round(x)) }),
    row('Size', null),
    slider({ value: scale, min: 0.5, max: 2.5, step: 0.05, digits: 2, unit: '×', onInput: x => preview.style.setProperty('--khs', String(x)), onChange: x => setSetting('keymap_scale', round(x, 2)) }));
}

// ---- Camera
function cameraTab() {
  const look = lookControl();
  const parts = [];
  if (!look) {
    parts.push(h('div', { class: 'callout warn' }, ic('alert', 15), h('div', null, 'This profile has no camera control. Add one in Edit (F2) → Camera.')));
  } else {
    let tx = 0;
    const live = (k, v) => { clearTimeout(tx); tx = setTimeout(() => patchLook({ [k]: round(v, 3) }), 40); };
    parts.push(card('Sensitivity', 'crosshair',
      row('Sideways (X)', null), slider({ value: Number(look.sens_x ?? 1), min: 0.05, max: 5, step: 0.01, onInput: v => live('sens_x', v), onChange: v => patchLook({ sens_x: round(v, 3) }) }),
      row('Up / down (Y)', null), slider({ value: Number(look.sens_y ?? 1), min: 0.05, max: 5, step: 0.01, onInput: v => live('sens_y', v), onChange: v => patchLook({ sens_y: round(v, 3) }) }),
      h('div', { class: 'note' }, 'Changes apply at once, even while you aim. Saved to this profile a second later.'),
      // fire_sens_x / fire_sens_y: multipliers on the camera sensitivity while a fire button with "aim drag" is held
      h('div', { class: 'section-label', style: { marginTop: '10px' } }, 'While firing'),
      row('Sideways while firing', null, 'Times the camera sensitivity while you hold Fire and drag (1.00: the same)'),
      slider({ value: Number(look.fire_sens_x ?? 1), min: 0.25, max: 2.5, step: 0.01, onInput: v => live('fire_sens_x', v), onChange: v => patchLook({ fire_sens_x: round(v, 3) }) }),
      row('Up / down while firing', null),
      slider({ value: Number(look.fire_sens_y ?? 1), min: 0.25, max: 2.5, step: 0.01, onInput: v => live('fire_sens_y', v), onChange: v => patchLook({ fire_sens_y: round(v, 3) }) })));
    parts.push(mouseCard({ S, setSetting, live: liveNum }));
    const extras = [];
    const curve = ['off', 'custom', 'measured'].includes(look.far_curve) ? look.far_curve : (Number(look.far_damping) > 0 ? 'custom' : 'off');
    extras.push(h('div', { class: 'stack' }, row('Long-drag fix', null, 'Many games turn faster the farther one drag goes; this cancels that so every turn follows the mouse'),
      seg([['off', 'Off'], ['custom', 'Custom'], ['measured', 'Measured']], curve, v => { patchLook(v === 'custom' && !(Number(look.far_damping) > 0) ? { far_curve: v, far_damping: 4 } : { far_curve: v }); renderDock(true); }, 'full small')));
    if (curve === 'custom') {
      extras.push(row('Fix strength', null), slider({ value: Number(look.far_damping ?? 4), min: 0, max: 20, step: 0.5, digits: 1, onChange: v => patchLook({ far_damping: round(v, 2) }) }));
    }
    extras.push(row('Past the screen edge', toggle(look.offscreen !== false, v => patchLook({ offscreen: v })), 'The finger may slide off the screen instead of lifting'));
    extras.push(row('Start nudge', null, 'Skips the game\'s dead zone at the start of each new camera touch (px)'),
      slider({ value: Number(look.start_kick ?? 0), min: 0, max: 40, step: 1, digits: 0, onChange: v => patchLook({ start_kick: Math.round(v) }) }));
    extras.push(row('Invert up / down', toggle(!!look.invert_y, v => patchLook({ invert_y: v }))));
    extras.push(row('Steady sensitivity', toggle(S.settings.steady_sens !== false, v => setSetting('steady_sens', v)),
      'After a fast move, at the next short pause the camera gets a fresh finger, so the game never turns faster or slower than your mouse'));
    parts.push(card('Behaviour', 'sliders', ...extras));
  }
  if (!look) parts.push(mouseCard({ S, setSetting, live: liveNum }));
  parts.push(card('Advanced', 'cpu',
    row('Rest before the finger re-lands', null, 'After this pause a wandered camera finger goes back to its start point (ms)'),
    slider({ value: Number(S.settings.look_recenter_ms ?? 90), min: 40, max: 250, step: 5, digits: 0, onChange: v => setSetting('look_recenter_ms', Math.round(v)) })));
  return h('div', { class: 'fade-in stack' }, parts);
}

// ---- Mirror
function mirrorTab() {
  const m = S.state?.mirror || {};
  const on = S.settings.mirror !== false;
  const size = S.settings.mirror_size || '720p';
  const parts = [card('Phone screen on the PC', 'monitor',
    row(h('span', null, 'Show the phone screen ', h('kbd', null, 'F7')), toggle(on, v => setSetting('mirror', v))),
    h('div', { class: 'row' }, h('span', { class: `dot ${m.showing ? 'good' : on ? 'warn' : ''}` }), h('div', { class: 'lab' }, live('fps'))),
    m.error ? h('div', { class: 'callout warn' }, ic('alert', 15), h('div', null, m.error)) : null)];
  parts.push(card('Picture', 'image',
    h('div', { class: 'stack' }, row('Quality', null), seg([['720p', '720p'], ['1080p', '1080p'], ['native', 'Native']], size, v => setSetting('mirror_size', v))),
    size !== '720p' ? h('div', { class: 'callout info' }, ic('info', 15), h('div', null, 'Measured on your phone: 1080p shows the picture about 15 ms later than 720p.')) : null,
    h('div', { class: 'stack' }, row('Max frames per second', null), seg([[60, '60'], [90, '90'], [120, '120']], Number(S.settings.mirror_fps ?? 60), v => setSetting('mirror_fps', v))),
    row('GPU decoding', toggle(S.settings.mirror_gpu !== false, v => setSetting('mirror_gpu', v)), 'About half the CPU of software decoding'),
    row('Sound on the PC', toggle(!!S.settings.mirror_audio, v => setSetting('mirror_audio', v))),
    row('Turn the phone screen off', toggle(!!S.settings.mirror_screen_off, v => setSetting('mirror_screen_off', v)), 'Saves the phone battery while you watch the PC')));
  parts.push(h('div', { class: 'btnrow' },
    btn('Restart the mirror', { icon: 'refresh', sm: true, onClick: () => ipc('mirrorRestart') }),
    btn('Full view', { icon: 'maximize', sm: true, kind: 'ghost', kbd: 'F11', onClick: () => ipc('fullView') })));
  parts.push(h('div', { class: 'note' }, 'While the mirror shows and the mouse is locked, the cursor stays on the phone picture and a click taps the phone there. F6 frees it.'));
  return h('div', { class: 'fade-in stack' }, parts);
}

// ---- Phone (touch timing, auto profile, hotkeys)
// v27: the touch engine card (Phone tab)
function engineCard() {
  const virt = S.settings.touch_engine === 'virtual';
  const st = S.state?.link?.touchEngine || '';
  const connected = S.state?.link?.state === 'connected';
  let line;
  let cls = 'info';
  if (!virt) line = 'Injection: PhoneKey hands each touch to Android directly (the default).';
  else if (!connected) line = 'Asked for. The phone checks it when it connects.';
  else if (st === 'checking' || !st) line = 'Checking on the phone: making the device and testing one touch on PhoneKey\'s own window (never the game)…';
  else if (st.startsWith('on')) { line = `Working: ${st.slice(3).replace(/^\(|\)$/g, '')}.`; cls = 'good'; }
  else { line = `Not in use, PhoneKey is injecting: ${st.replace(/^off \(|\)$/g, '').replace(/; PhoneKey keeps injecting touches$/, '')}.`; cls = 'warn'; }
  return card('Touch engine', 'zap',
    seg([['inject', 'Injection'], ['virtual', 'Virtual touchscreen']], virt ? 'virtual' : 'inject', v => { setSetting('touch_engine', v); renderDock(true); }),
    h('div', { class: `callout ${cls}` }, ic(cls === 'good' ? 'check' : cls === 'warn' ? 'alert' : 'info', 15), h('div', null, line)),
    h('div', { class: 'note' }, 'Virtual touchscreen (experimental): PhoneKey makes a real touchscreen device in the phone\'s Linux kernel (USB debugging is enough, no root) and its fingers travel the same road as your own finger on the glass. Some phones do not allow it; PhoneKey then keeps injecting.'),
    virt ? h('div', { class: 'note' }, 'With it: Android picks the pointer ids; the camera cannot go past the screen edge (it lands again near the edge instead); Instant touches, Even turns and Touch timing do not apply. If it feels worse, switch back: nothing else changes.') : null);
}

function touchTab() {
  const frame = S.settings.touch_timing !== 'classic';
  const p = S.profile || {};
  // v28 auto buffer: the phone adapts the buffer to the link; the slider becomes its upper bound (at least 2 ms)
  const autoBuf = S.settings.auto_buffer === true;
  const parts = [keymapCard(), hudCard(), engineCard(), card('Response', 'zap',
    row('Fast display', toggle(S.settings.fast_display !== false, v => setSetting('fast_display', v)), 'Keeps the phone at its fast refresh rate while you play: each game frame is shown about 30 ms sooner'),
    row('Instant touches', toggle(S.settings.instant_delivery !== false, v => setSetting('instant_delivery', v)), 'The game gets every mouse movement at once instead of once per display frame: steadier turns, less delay'),
    row('Even turns', toggle(S.settings.even_turns === true, v => setSetting('even_turns', v)), 'Evens out the game\'s long and short frames: a flick turns the same every time (adds about 8 ms)'),
    row('Smooth a slow mouse (125 Hz)', toggle(S.settings.smooth_mouse === true, v => setSetting('smooth_mouse', v)), 'Spreads a 125 Hz mouse\'s jumps over the camera updates in between. Best with Even turns off'),
    row('Wide re-lands', toggle(S.settings.wide_relands === true, v => setSetting('wide_relands', v)), 'Long turns: when the camera finger runs out of room it lands again on the far side, so long left turns (and turns while sprinting) lose less. Changes how long turns feel.'),
    row('USB priority boost', toggle(S.settings.adb_boost !== false, v => setSetting('adb_boost', v)), 'Runs the adb server that carries the touches at a higher priority, without Windows power throttling'),
    row('USB burst mode (experimental)', toggle(S.settings.adb_burst_mode === true, v => setSetting('adb_burst_mode', v)), 'Lets adb send the next touches before the phone acknowledges the last ones (when the phone supports it). Takes effect the next time PhoneKey starts adb')),
  card('Touch timing', 'gauge',
    seg([['frame', 'Frame-aligned'], ['classic', 'Classic']], frame ? 'frame' : 'classic', v => { setSetting('touch_timing', v); renderDock(true); }),
    h('div', { class: 'note' }, frame ? 'Touches carry exact timestamps so the game smooths each frame.' : 'Each touch is stamped when the phone injects it.'),
    frame ? row('Key-press smoothing', toggle(S.settings.key_smoothing !== false, v => setSetting('key_smoothing', v)), 'A key pressed mid-turn no longer makes that frame\'s camera step uneven') : null,
    row('Auto buffer', toggle(autoBuf, v => setSetting('auto_buffer', v)), 'The phone fits the buffer to how steady your USB link is, about 1% late touches or fewer with the least delay'),
    autoBuf
      ? row('Smoothing buffer: upper bound', live('bufNow', 'dim'), 'Auto buffer never holds a touch longer than this (ms; 2 at the least)')
      : row('Smoothing buffer', null, 'The least time the phone holds each touch, to even out USB hiccups (ms). 1.5 to 2 is normal (about 1% of touches late); higher adds delay to every touch'),
    slider({ value: Number(S.settings.phone_buffer_ms ?? 2), min: 0, max: 10, step: 0.5, digits: 1, onChange: v => setSetting('phone_buffer_ms', round(v, 1)) }),
    !autoBuf && Number(S.settings.phone_buffer_ms ?? 2) < 1 ? h('div', { class: 'callout warn' }, ic('alert', 15), h('div', null,
      'Below 1 ms the phone plays every touch the moment it arrives, so each USB hiccup (usually under 1 ms, sometimes 2 to 5 ms) reaches the game as uneven timing, and the Health tab counts most touches (65 to 82% in a play test with 0) as late. Turns can feel less even. Set it back to 1.5 or 2 if that happens.')) : null)];

  const pp = S.settings.package_profiles || {};
  const learned = Object.entries(pp);
  const fg = S.state?.fg;
  parts.push(card('Auto profile', 'zap',
    row('Open the right profile by itself', toggle(S.settings.auto_profile !== false, v => setSetting('auto_profile', v)), 'When a game comes to the front on the phone'),
    fg ? h('div', { class: 'kv' }, h('div', null, 'In front now'), h('div', null, S.state?.fgName || fg)) : null,
    learned.length ? h('div', { class: 'list' }, learned.map(([pkg, id]) => {
      const name = S.profiles.find(x => x.id === id)?.name || id;
      return h('div', { class: 'li' }, h('div', { class: 'tico tc-look' }, ic('phone', 14)), h('div', { class: 'main' }, h('div', { class: 'n' }, name), h('div', { class: 's' }, pkg)),
        ibtn('x', { sm: true, danger: true, title: 'Forget', onClick: () => { const n = { ...pp }; delete n[pkg]; setSetting('package_profiles', n); renderDock(true); } }));
    })) : h('div', { class: 'note' }, 'Nothing learned yet. Play 20 s with mouse look and PhoneKey remembers which profile goes with the game.'),
    fg && S.profileId && pp[fg] !== S.profileId ? btn(`Use "${p.name}" for ${S.state?.fgName || fg}`, { sm: true, kind: 'ghost', icon: 'link', onClick: () => { setSetting('package_profiles', { ...pp, [fg]: S.profileId }); renderDock(true); } }) : null));

  const keyCap = (label, field, sub) => {
    const capturing = S.capturing && S.capField === field;
    const b = h('button', { class: `keycap ${p[field] ? '' : 'empty'} ${capturing ? 'capturing' : ''}` }, capturing ? 'Press a key…' : (p[field] ? keyLabel(p[field]) : 'Not set'));
    b.addEventListener('click', () => {
      S.capField = field;
      startCapture(name => { S.capField = null; if (name !== null) ipc('profile.keys', { patch: { [field]: name === '' ? null : name } }); renderDock(true); });
    });
    return row(label, b, sub);
  };
  parts.push(card('This profile\'s hotkeys', 'keyboard',
    keyCap('Mouse look on / off', 'look_toggle_key'),
    keyCap('Free cursor (hold)', 'free_cursor_key', 'Hold it to use the cursor without turning mouse look off'),
    keyCap('Mouse lock', 'lock_key')));
  parts.push(defaultSetupCard());
  return h('div', { class: 'fade-in stack' }, parts);
}

// ---- Health
function healthTab() {
  const hl = S.health || { lines: [], warnings: [], notes: [] };
  const l = S.state?.link || {};
  const parts = [];
  if (hl.warnings?.length) parts.push(h('div', { class: 'callout warn' }, ic('alert', 15), h('div', null, hl.warnings.map(w => h('div', null, w)))));
  else parts.push(h('div', { class: 'callout good' }, ic('check', 15), h('div', null, 'Nothing is slowing the game down right now.')));
  parts.push(card('Checks', 'pulse', h('div', null, (hl.lines || []).map(x => h('div', { class: 'hline' },
    h('span', { class: `dot ${x.level === 'good' ? 'good' : x.level === 'warn' ? 'warn' : ''}` }), h('span', { class: 'lab' }, x.label), h('span', { class: 'val' }, x.value)))),
  (hl.notes || []).map(n => h('div', { class: 'note' }, n))));
  const acts = [];
  if (hl.performancePlan && hl.laptopWarn) acts.push(btn(`Use the "${hl.performancePlan}" power plan`, { icon: 'power', sm: true, onClick: () => ipc('performancePlan') }));
  if ((l.otherAdb || []).length) acts.push(btn('Stop the other adb', { icon: 'x', sm: true, kind: 'danger-ghost', onClick: () => ipc('stopOtherAdb') }));
  acts.push(btn('Open the log', { icon: 'log', sm: true, kind: 'ghost', onClick: () => ipc('openLog') }));
  parts.push(h('div', { class: 'btnrow' }, acts));
  return h('div', { class: 'fade-in stack' }, parts);
}

// ---------------------------------------------------------------- status bar

function renderStatus() {
  const e = S.state?.engine || {};
  const p = S.profile || {};
  const it = (on, iconName, text, key) => h('span', { class: `it ${on ? 'on' : ''}` }, ic(iconName, 13), text, key ? h('kbd', null, key) : null);
  const items = S.play
    ? [
      it(e.look, 'mouse', e.look ? 'Mouse look on' : 'Mouse look off', keyLabel(p.look_toggle_key)),
      it(false, 'hand', 'Free cursor (hold)', keyLabel(p.free_cursor_key)),
      it(e.lock, e.lock ? 'lock' : 'unlock', e.lock ? 'Locked' : 'Unlocked', keyLabel(p.lock_key)),
      e.native === false ? h('span', { class: 'it', style: { color: 'var(--warn)' } }, ic('alert', 13), 'Raw input is not running: mouse look will not work') : null,
    ]
    : [it(true, 'edit', 'Editing: changes save by themselves'), it(false, 'move', 'Drag · wheel resizes · right-click adds · Ctrl+Z undoes')];
  $('status').replaceChildren(...items.filter(Boolean), h('span', { class: 'grow' }),
    h('span', { class: 'it' }, h('kbd', null, 'F1'), 'shortcuts'), h('span', { class: 'it' }, h('kbd', null, 'Ctrl'), h('kbd', null, 'K'), 'commands'),
    h('span', { class: 'it' }, `PhoneKey ${S.version}`));
}

// ---------------------------------------------------------------- capture, macro test

function startCapture(cb) {
  S.capturing = true;
  S.captureCb = cb;
  ipc('capture', { on: true });
  renderDock(true);
}

function testMacro(i) {
  if (S.testing) { ipc('stopTest'); return; }
  if (!connected()) { toast('Testing a macro needs the phone connected', 'warn'); return; }
  E.save();
  S.testing = true;
  ipc('testMacro', { profile: E.draft, index: i });
  renderDock(true);
}

// ---------------------------------------------------------------- help, welcome, palette

function help() {
  const k = (keys, t) => h('div', { class: 'k' }, h('span', null, t), h('div', { class: 'keys-wrap' }, keys.map(x => h('kbd', null, x))));
  const p = S.profile || {};
  modal('Shortcuts and help', () => h('div', null,
    h('div', { class: 'section-label', style: { marginBottom: '6px' } }, 'While playing'),
    h('div', { class: 'keygrid' },
      k([keyLabel(p.look_toggle_key) || '--'], 'Mouse look on / off'),
      k([keyLabel(p.free_cursor_key) || '--'], 'Free cursor (hold)'),
      k([keyLabel(p.lock_key) || '--'], 'Mouse lock on / off'),
      k(['F8'], 'Pause / resume mapping'),
      k(['F9'], 'Record a macro'),
      k(['F5'], 'Screenshot of the phone'),
      k(['F7'], 'Mirror on / off'),
      k(['F11'], 'Full view'),
      k([hudKey()], 'Performance HUD on / off'),
      k([keymapKey()], 'Key hints on / off'),
      k([blackboxKey()], 'That felt wrong: save the last 15 s')),
    h('div', { class: 'note', style: { marginTop: '6px' } }, 'That felt wrong: PhoneKey always keeps the last 15 seconds (keys, mouse, every touch, the phone link). The key writes them to blackbox\\<date>_<time>.json in the PhoneKey folder, to look at later or to hand to whoever tunes PhoneKey. Nothing leaves the PC.'),
    h('div', { class: 'section-label', style: { margin: '14px 0 6px' } }, 'Anywhere'),
    h('div', { class: 'keygrid' },
      k(['F2'], 'Play / Edit'), k(['F1'], 'This help'), k(['Ctrl', 'K'], 'Commands (when the mouse is free)'), k(['Esc'], 'Close a dialog')),
    h('div', { class: 'section-label', style: { margin: '14px 0 6px' } }, 'Getting started'),
    h('ol', { class: 'steps' },
      h('li', null, h('div', null, 'Plug the phone in with USB debugging on. The phone appears by itself.')),
      h('li', null, h('div', null, 'Pick your game\'s profile at the top, or make one: Edit (F2), then drag buttons onto the screenshot.')),
      h('li', null, h('div', null, 'Press ', h('b', null, keyLabel(p.look_toggle_key) || 'the mouse look key'), ' in the game to aim with the mouse. Tune it in Camera, style your crosshair in Aim.'))),
    h('div', { class: 'btnrow' }, btn('Open the log', { icon: 'log', sm: true, kind: 'ghost', onClick: () => ipc('openLog') }), btn('Profiles folder', { icon: 'folder', sm: true, kind: 'ghost', onClick: () => ipc('openFolder') }))), { wide: true });
}

// first start: the welcome; news = true: the same list opened from the "New in PhoneKey 32" card or the palette
function welcome(news = false) {
  modal(news ? 'What’s new in PhoneKey 32' : 'Welcome to PhoneKey', close => h('div', null,
    h('p', { class: 'dim', style: { marginTop: 0 } }, news
      ? 'PhoneKey 32 lets you make the phone screen yours: crosshair, cursor and how fast the camera follows your mouse.'
      : 'Play your phone games with a keyboard and mouse, on the phone itself or on the PC screen. Your phone runs the game; PhoneKey turns keys and mouse moves into touches over USB.'),
    h('div', { class: 'stack' },
      news ? null : feat('usb', 'Plug in, that is it', 'Turn on USB debugging on the phone and plug it in. No root, nothing to install on the phone by hand: PhoneKey brings its own helper.'),
      news ? null : feat('layers', 'Profiles for every game', 'Put buttons, a joystick, the camera and macros on a screenshot of the game (Edit, F2). PhoneKey opens the right profile when a game comes to the front.'),
      feat('target', 'Crosshair designer', 'Nine shapes, any colour, size, thickness, centre gap, outline and opacity, with a live preview (Aim tab).'),
      feat('mouse', 'Phone cursor options', 'Show the cursor on the phone or not; arrow, dot or ring, any colour and size (Aim tab).'),
      feat('gauge', 'Mouse rate control', 'Camera updates from 250 Hz up to the fastest your mouse reports, or Max (Camera tab).'),
      feat('monitor', 'Mirror on the PC', 'See the phone screen inside PhoneKey with low delay, or keep playing on the phone (F7).'),
      feat('gantt', 'Latency X-ray', `Every millisecond from mouse to screen, a performance HUD on the phone (${hudKey()}) and a short report after each session.`)),
    h('div', { class: 'mf' },
      btn('Design your crosshair', { icon: 'target', kind: 'ghost', onClick: () => { close(); goTab('aim'); } }),
      btn(news ? 'Got it' : 'Let\'s play', { kind: 'primary', onClick: close }))), { onClose: () => { if (!S.settings.seen_intro) setSetting('seen_intro', true); markNewsSeen(); renderDock(true); } });
  function feat(icon, t, d) {
    return h('div', { class: 'row', style: { alignItems: 'flex-start' } }, h('div', { class: 'tico tc-tap', style: { width: '30px', height: '30px', borderRadius: '8px', display: 'grid', placeItems: 'center', flex: 'none' } }, ic(icon, 16)),
      h('div', { class: 'lab' }, h('b', { style: { color: 'var(--text)' } }, t), h('small', null, d)));
  }
}

function commands() {
  const e = S.state?.engine || {};
  const list = [
    { label: S.play ? 'Switch to Edit mode' : 'Switch to Play mode', icon: S.play ? 'edit' : 'play', kbd: 'F2', run: () => setMode(!S.play) },
    { label: e.look ? 'Mouse look off' : 'Mouse look on', icon: 'mouse', run: () => ipc('look') },
    { label: e.lock ? 'Unlock the mouse' : 'Lock the mouse', icon: 'lock', run: () => ipc('lock') },
    { label: e.enabled === false ? 'Resume mapping' : 'Pause mapping', icon: 'pause', kbd: 'F8', run: () => ipc('enabled') },
    { label: e.recording ? 'Stop recording the macro' : 'Record a macro', icon: 'record', kbd: 'F9', run: () => ipc('record') },
    { label: S.settings.mirror !== false ? 'Mirror off' : 'Mirror on', icon: 'monitor', kbd: 'F7', run: () => setSetting('mirror', S.settings.mirror === false) },
    { label: 'Restart the mirror', icon: 'refresh', run: () => ipc('mirrorRestart') },
    { label: 'Full view', icon: 'maximize', kbd: 'F11', run: () => ipc('fullView') },
    { label: 'Screenshot of the phone', icon: 'image', kbd: 'F5', run: () => ipc('screenshot') },
    { label: 'That felt wrong: save the last 15 seconds', icon: 'alert', kbd: blackboxKey(), run: () => ipc('blackbox') },
    { label: 'Black box viewer: what happened in a saved moment', icon: 'eye', run: openBlackBox },
    { label: S.settings.phone_hud === true ? 'Performance HUD off' : 'Performance HUD on', icon: 'gauge', kbd: hudKey(), run: () => setSetting('phone_hud', S.settings.phone_hud !== true) },
    { label: S.settings.keymap_overlay !== false ? 'Key hints off' : 'Key hints on', icon: 'keyboard', kbd: keymapKey(), run: () => setSetting('keymap_overlay', S.settings.keymap_overlay === false) },
    { label: 'Crosshair designer', icon: 'target', run: () => goTab('aim') },
    { label: S.settings.phone_cursor !== false ? 'Hide the cursor on the phone' : 'Show the cursor on the phone', icon: 'mouse', run: () => setSetting('phone_cursor', S.settings.phone_cursor === false) },
    { label: 'Latency X-ray: every millisecond from mouse to screen', icon: 'gantt', run: () => goTab('xray') },
    { label: 'Open the sessions folder', icon: 'history', run: () => ipc('openSessions') },
    { label: 'What’s new in PhoneKey 32', icon: 'sparkle', run: () => welcome(true) },
    { label: 'New profile…', icon: 'plus', run: newProfile },
    { label: 'Import a profile…', icon: 'import', run: () => ipc('profile.import') },
    { label: 'Duplicate this profile', icon: 'copy', run: () => { E.save(); ipc('profile.duplicate'); } },
    { label: 'Rename this profile…', icon: 'rename', run: renameProfile },
    { label: 'Delete this profile…', icon: 'trash', run: deleteProfile },
    { label: 'Open the profiles folder', icon: 'folder', run: () => ipc('openFolder') },
    { label: 'Open the log', icon: 'log', run: () => ipc('openLog') },
    { label: 'Use the Performance power plan', icon: 'power', run: () => ipc('performancePlan') },
    { label: 'Stop another adb', icon: 'x', run: () => ipc('stopOtherAdb') },
    { label: 'Show or hide the side panel', icon: 'panel', run: toggleDock },
    { label: 'Shortcuts and help', icon: 'help', kbd: 'F1', run: help },
    ...PLAY_TABS.map(([id, label, icon]) => ({ label: `Go to ${label}`, icon, run: () => { if (!S.play) setMode(true); S.tab = id; renderDockTabs(); renderDock(true); } })),
    ...S.profiles.map(p => ({ label: `Open profile: ${p.name}`, sub: p.package || `${p.controls} controls`, icon: 'layers', run: () => openProfile(p.id) })),
  ];
  if (!S.play) list.splice(1, 0, ...Object.entries(TYPES).map(([t, m]) => ({ label: `Add ${m.title}`, icon: m.icon, run: () => E.add(t) })));
  return list;
}

function palette() {
  if (overlayOpen()) return;
  const all = commands();
  let sel = 0;
  let shown = all;
  const input = h('input', { placeholder: 'Type a command or a profile name…' });
  const res = h('div', { class: 'res' });
  const scrim = h('div', { class: 'scrim' });
  const box = h('div', { class: 'palette' }, h('div', { class: 'pin' }, ic('search', 18), input, h('kbd', null, 'Esc')), res);
  const o = { close: () => { scrim.remove(); box.remove(); } };
  const close = () => { closeTop(); };
  function fill() {
    const q = input.value.trim().toLowerCase();
    shown = !q ? all : all.map(c => [c, score(c.label.toLowerCase(), q)]).filter(x => x[1] > 0).sort((a, b) => b[1] - a[1]).map(x => x[0]);
    sel = Math.min(sel, Math.max(0, shown.length - 1));
    res.replaceChildren(...shown.slice(0, 60).map((c, i) => {
      const b = h('button', { class: `mi ${i === sel ? 'active' : ''}` }, ic(c.icon || 'chevronRight', 15), h('div', { class: 'grow' }, h('div', { class: 't' }, c.label), c.sub ? h('div', { class: 'sub' }, c.sub) : null), c.kbd ? h('kbd', null, c.kbd) : null);
      b.addEventListener('click', () => { close(); c.run(); });
      b.addEventListener('pointermove', () => { if (sel !== i) { sel = i; mark(); } });
      return b;
    }));
    if (!shown.length) res.append(h('div', { class: 'note', style: { padding: '12px' } }, 'No match.'));
  }
  function mark() { [...res.children].forEach((c, i) => c.classList?.toggle('active', i === sel)); res.children[sel]?.scrollIntoView({ block: 'nearest' }); }
  function score(t, q) {
    if (t.includes(q)) return 100 - t.indexOf(q);
    let i = 0;
    for (const ch of t) { if (ch === q[i]) i++; if (i === q.length) return 10; }
    return 0;
  }
  input.addEventListener('input', () => { sel = 0; fill(); });
  input.addEventListener('keydown', e => {
    if (e.key === 'ArrowDown') { sel = Math.min(shown.length - 1, sel + 1); mark(); e.preventDefault(); }
    else if (e.key === 'ArrowUp') { sel = Math.max(0, sel - 1); mark(); e.preventDefault(); }
    else if (e.key === 'Enter') { const c = shown[sel]; if (c) { close(); c.run(); } }
  });
  scrim.addEventListener('pointerdown', close);
  document.getElementById('layer').append(scrim, box);
  pushPalette(o);
  fill();
  setTimeout(() => input.focus(), 10);
}
// the palette joins the overlay stack of ui.js (Esc closes the top one)
function pushPalette(o) { pushOverlay(o); }

// ---------------------------------------------------------------- keyboard routing

function isTyping(el) {
  return el && (el.tagName === 'INPUT' && !['range', 'checkbox', 'button'].includes(el.type) || el.tagName === 'TEXTAREA' || el.tagName === 'SELECT' || el.isContentEditable);
}

function updateBlock() {
  const overlay = overlayOpen();
  const block = overlay || isTyping(document.activeElement);
  if (block !== S.block || overlay !== S.overlay) {
    S.block = block;
    S.overlay = overlay;
    ipc('block', { on: block, overlay });
  }
}
setOverlayListener(() => { updateBlock(); });
document.addEventListener('focusin', updateBlock);
document.addEventListener('focusout', () => setTimeout(updateBlock, 0));

document.addEventListener('keydown', e => {
  if (S.capturing) { e.preventDefault(); e.stopPropagation(); return; } // the engine reads the key being bound
  if (S.play && !S.block) {
    // game keys: the engine thread has them already (F-keys too); the page must not act on them
    e.preventDefault();
    e.stopPropagation();
    return;
  }
  const k = e.key;
  if (k === 'Escape') { if (closeTop()) { e.preventDefault(); return; } }
  if (k === 'F1') { e.preventDefault(); if (!overlayOpen()) help(); return; }
  if (k === 'F2') { e.preventDefault(); setMode(!S.play); return; }
  if (k === 'F5') { e.preventDefault(); ipc('screenshot'); return; }
  if (k === 'F7') { e.preventDefault(); setSetting('mirror', S.settings.mirror === false); return; }
  if (k === 'F11') { e.preventDefault(); ipc('fullView'); return; }
  if ((e.ctrlKey || e.metaKey) && (k === 'k' || k === 'K')) { e.preventDefault(); palette(); return; }
  if (isTyping(e.target) || overlayOpen()) return;
  if (!S.play && E.key(e)) e.preventDefault();
}, true);
document.addEventListener('keyup', e => { if (S.play && !S.block) e.preventDefault(); }, true);

// ---------------------------------------------------------------- render all

function renderAll() {
  document.body.classList.toggle('play', S.play);
  document.body.classList.toggle('edit', !S.play);
  renderTop();
  renderDockTabs();
  renderDock(true);
  renderStatus();
  renderStage();
}

new ResizeObserver(() => renderStage()).observe($('stage'));
window.addEventListener('resize', () => renderStage());
matchMedia(`(resolution: ${devicePixelRatio}dppx)`).addEventListener?.('change', () => { S.lastGeom = ''; renderStage(); });

renderAll();
ipc('ready');
