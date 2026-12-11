// PhoneKey 32: the session report card and the list of recent sessions (v28/PLAN.md F3; the app sends
// {"t":"session","last":{...}|null,"recent":[...]} with the init message and whenever a session ends).
import { h, ic, btn, ibtn, toggle, row } from './ui.js';

const num = v => typeof v === 'number' && Number.isFinite(v);
const f1 = v => (num(v) ? v.toFixed(1) : '--');
const f0 = v => (num(v) ? String(Math.round(v)) : '--');

// the session shown in the big card when the tester picked one from the list (by file name); null = the last one
let picked = null;

/** "2026-11-28 16:18:45" -> Date (local time), or null. */
function parseTime(s) {
  const m = /^(\d{4})-(\d\d)-(\d\d)[ T](\d\d):(\d\d)(?::(\d\d))?/.exec(String(s || ''));
  return m ? new Date(+m[1], +m[2] - 1, +m[3], +m[4], +m[5], +(m[6] || 0)) : null;
}
const hhmm = d => `${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`;
const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];
function dayName(d) {
  const now = new Date();
  const day = x => new Date(x.getFullYear(), x.getMonth(), x.getDate()).getTime();
  const diff = Math.round((day(now) - day(d)) / 86400000);
  if (diff === 0) return 'Today';
  if (diff === 1) return 'Yesterday';
  return `${d.getDate()} ${MONTHS[d.getMonth()]}${d.getFullYear() === now.getFullYear() ? '' : ` ${d.getFullYear()}`}`;
}
function when(s) {
  const a = parseTime(s.start);
  const b = parseTime(s.end);
  if (!a) return String(s.start || 'Session');
  return `${dayName(a)} ${hhmm(a)}${b ? `–${hhmm(b)}` : ''}`;
}
const mins = s => (num(s.minutes) ? `${s.minutes < 10 ? s.minutes.toFixed(1) : Math.round(s.minutes)} min` : '');

/** good / warn / bad: the app's own word when it sends one, else from the numbers. */
export function sessionLevel(s) {
  if (['good', 'warn', 'bad'].includes(s.level)) return s.level;
  const fps = s.fps?.avg;
  const late = s.latePct ?? 0;
  const stalls = s.stalls ?? 0;
  const thermal = s.phone?.thermalMax ?? 0;
  if ((num(fps) && fps < 45) || late > 8 || stalls > 5 || thermal >= 3) return 'bad';
  if ((num(fps) && fps < 55) || late > 4 || stalls > 2 || (s.jankPct ?? 0) > 6 || thermal >= 2) return 'warn';
  return 'good';
}

/** What makes the cards rebuild. */
export function sessionSig(sessions) {
  if (!sessions) return 'none';
  return `${sessions.last?.file || sessions.last?.start || ''}|${(sessions.recent || []).length}|${(sessions.recent || [])[0]?.file || ''}|${picked}`;
}

function stat(label, value, unit, sub) {
  return h('div', { class: 'ses-stat' },
    h('div', { class: 'ses-stat-l' }, label),
    h('div', { class: 'ses-stat-n' }, value, unit && value !== '--' ? h('span', null, unit) : null),
    sub ? h('div', { class: 'ses-stat-s' }, sub) : null);
}

function details(s) {
  const p = s.phone || {};
  const rtt = s.rtt || {};
  const tempLine = num(p.tempStart) && num(p.tempEnd) ? `${f1(p.tempStart)} → ${f1(p.tempEnd)}${num(p.tempMax) && p.tempMax > p.tempEnd + 0.05 ? ` (max ${f1(p.tempMax)})` : ''}` : '';
  const foot = [];
  if (num(s.mouseHz) && s.mouseHz > 0) foot.push(`mouse ${Math.round(s.mouseHz)} Hz`); // v28: the mouse's report rate, when the app measured it
  if (num(s.touches)) foot.push(`${s.touches.toLocaleString('en-US')} touches`);
  if (num(s.blackboxes)) foot.push(`${s.blackboxes} black box${s.blackboxes === 1 ? '' : 'es'}`);
  return [
    h('div', { class: 'ses-grid' },
      stat('Mouse to screen', f0(s.e2e?.median), 'ms', num(s.e2e?.p95) ? `p95 ${f0(s.e2e.p95)} ms` : ''),
      stat('Game', f1(s.fps?.avg), 'fps', num(s.fps?.low1) ? `1% low ${f1(s.fps.low1)}` : ''),
      stat('Frame time p95', f1(s.frameP95), 'ms', num(s.jankPct) ? `${f1(s.jankPct)} % uneven` : ''),
      stat('USB round trip', f1(rtt.median), 'ms', [num(rtt.p99) ? `p99 ${f1(rtt.p99)}` : '', num(rtt.max) ? `max ${f0(rtt.max)}` : ''].filter(Boolean).join(' · ')),
      stat('Late touches', f1(s.latePct), '%', num(s.stalls) ? `${s.stalls} stall${s.stalls === 1 ? '' : 's'} over 50 ms` : ''),
      stat('Phone', f1(num(p.tempMax) ? p.tempMax : p.tempEnd), '°C', tempLine),
      stat('At 120 Hz', f0(s.refresh120Pct), '%', 'of the time'),
      stat('Quick Ctrl taps', f1(s.quickCtrlPerMin), '/min', 'look off / on'),
      stat('Battery', f0(p.batteryEnd), '%', num(p.batteryStart) && num(p.batteryEnd) ? `${f0(p.batteryStart)} → ${f0(p.batteryEnd)} %` : '')),
    foot.length ? h('div', { class: 'ses-foot' }, foot.join(' · ')) : null,
  ];
}

/**
 * The "Last session" card and the recent list. ctx: { S, ipc, setSetting, rerender, profileName }.
 */
export function sessionCards(ctx) {
  const ss = ctx.S.sessions;
  const on = ctx.S.settings.session_reports !== false;
  const recent = (ss?.recent || []).filter(s => s && typeof s === 'object');
  const last = ss?.last && typeof ss.last === 'object' ? ss.last : recent[0] || null;
  const shown = (picked && recent.find(s => s.file === picked)) || last;
  if (picked && shown === last) picked = null;
  const folder = ibtn('folder', { sm: true, title: 'Open the sessions folder', onClick: () => ctx.ipc('openSessions') });
  const reportsRow = row('Keep a report of each session', toggle(on, v => ctx.setSetting('session_reports', v)), 'From the first touch to disconnecting; sessions under a minute are not kept');

  let body;
  if (!shown) {
    body = [
      h('div', { class: 'ses-empty' }, ic('history', 18), h('div', null,
        h('b', null, on ? 'No session yet' : 'Session reports are off'),
        h('div', null, on ? 'Play for a minute or more. When you disconnect or close PhoneKey, the report shows up here with a one-line verdict.' : 'Turn them on below to get a short report after each session.'))),
    ];
  } else {
    const lv = sessionLevel(shown);
    const isLast = shown === last;
    const prof = ctx.profileName(shown.profile);
    body = [
      h('div', { class: 'ses-when' },
        h('span', null, when(shown)), mins(shown) ? h('span', null, mins(shown)) : null,
        !isLast ? h('button', { class: 'ses-back', onclick: () => { picked = null; ctx.rerender(); } }, 'Back to the last') : null),
      prof ? h('div', { class: 'ses-prof' }, prof) : null,
      h('div', { class: `ses-verdict ${lv}` }, ic(lv === 'good' ? 'check' : 'alert', 16), h('div', null, String(shown.verdict || (lv === 'good' ? 'Smooth.' : 'Some trouble: see the numbers.')))),
      ...details(shown).filter(Boolean),
    ];
  }
  const main = h('div', { class: 'card ses-card' },
    h('div', { class: 'card-h' }, ic('history', 16), h('h3', null, shown && shown !== last ? 'Session' : 'Last session'), folder),
    ...body,
    reportsRow);

  const out = [main];
  if (recent.length > 1 || (recent.length === 1 && recent[0] !== shown)) {
    const list = h('div', { class: 'list ses-list' }, recent.slice(0, 20).map(s => {
      const lv = sessionLevel(s);
      const b = h('button', { class: `li ses-li ${s === shown ? 'sel' : ''}` },
        h('span', { class: `dot ${lv}` }),
        h('div', { class: 'main' },
          h('div', { class: 'n' }, when(s), mins(s) ? h('span', { class: 'ses-min' }, ` · ${mins(s)}`) : null),
          h('div', { class: 's' }, String(s.verdict || ''))),
        h('div', { class: 'ses-li-n' }, num(s.e2e?.median) ? `${f0(s.e2e.median)} ms` : '', h('small', null, num(s.fps?.avg) ? `${f1(s.fps.avg)} fps` : '')));
      b.addEventListener('click', () => { picked = s === last ? null : s.file || null; ctx.rerender(); });
      return b;
    }));
    out.push(h('div', { class: 'card ses-recent' },
      h('div', { class: 'card-h' }, ic('layers', 16), h('h3', null, 'Recent sessions'), h('span', { class: 'xr-chip' }, String(recent.length))),
      list,
      btn('Open the sessions folder', { icon: 'folder', sm: true, kind: 'ghost', onClick: () => ctx.ipc('openSessions') })));
  }
  return out;
}
