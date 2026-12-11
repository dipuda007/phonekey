// PhoneKey 32 UI harness (classic script). Loads the real ui\index.html (its DOM and boot guard) and ui\app.js with a
// fake window.ipc that answers like app\src\app.rs: init, profiles, profile, state, health, xray, session. Page errors
// and the page's own ipc('log') lines show in a red box (and in --dump-dom output) so a headless run catches them.
(function () {
  const q = new URLSearchParams(location.search);
  const scene = q.get('scene') || 'play';
  const connected = scene !== 'waiting';
  const logs = [];
  function showLog(text) {
    logs.push(text);
    let box = document.getElementById('harness-log');
    if (!box) {
      box = document.createElement('pre');
      box.id = 'harness-log';
      box.style.cssText = 'position:fixed;left:8px;bottom:36px;z-index:999;max-width:60vw;max-height:40vh;overflow:auto;margin:0;padding:8px 10px;background:#3a0d12;color:#ffd0d5;font:11px/1.4 Consolas,monospace;border:1px solid #ff4d5e;border-radius:8px;white-space:pre-wrap';
      document.body.append(box);
    }
    box.textContent = logs.join('\n');
  }
  window.addEventListener('error', e => showLog(`error: ${e.message} at ${e.filename}:${e.lineno}`));

  // ---------------------------------------------------------------- sample data (shapes from app.rs and PLAN section 3)
  const settings = {
    last_profile: 'shooter', serial: null, look_rate_hz: 500, look_recenter_ms: 90, cursor_speed: 1.4,
    crosshair: 'always', crosshair_size: 14, crosshair_color: '#07ff18', mirror: false, mirror_size: 'native', mirror_fps: 120,
    mirror_audio: false, mirror_screen_off: false, mirror_gpu: true, phone_buffer_ms: 1, touch_timing: 'classic',
    touch_backdate_ms: 5, touch_min_gap_ms: 2, key_smoothing: true, record_camera: false, instant_delivery: true,
    fast_display: true, even_turns: true, blackbox_key: 'f10', auto_blackbox: false, touch_engine: 'inject',
    phone_cursor: true, auto_profile: true, package_profiles: { 'com.example.shooter': 'shooter' },
    dock_tab: q.get('tab') || 'xray', dock_open: true, seen_intro: q.get('modal') !== 'welcome', window: null,
    // v28
    phone_hud: q.get('hud') === '1', hud_key: 'f3', hud_corner: q.get('corner') || 'top-center', hud_scale: 1.0,
    smooth_mouse: false, frame_stats: true, auto_buffer: q.get('auto') === '1', session_reports: true, adb_boost: true,
    // v32
    crosshair_style: q.get('xs') || 'cross_dot', crosshair_thickness: 2, crosshair_gap: 4, crosshair_outline: true, crosshair_opacity: 100,
    cursor_style: 'arrow', cursor_color: '#ffd21f', cursor_scale: 100, mouse_hz_max: 1000, seen_v32: q.get('news') === '0',
    keymap_overlay: true, keymap_opacity: 70, keymap_scale: 1, keymap_key: 'f4', steady_sens: true,
  };
  const profile = {
    name: 'Shooter', look_toggle_key: 'left ctrl', free_cursor_key: 'left alt', lock_key: 'f6', aspect: 2,
    controls: [
      { type: 'look', x: 0.55, y: 0.62, range: 1, sens_x: 0.27, sens_y: 0.4, far_damping: 5, far_curve: 'custom', style: 'phonekey', label: 'Camera' },
      { type: 'joystick', x: 0.1759, y: 0.7879, radius: 0.1618, up: 'w', left: 'a', down: 's', right: 'd', label: 'Move' },
      { type: 'tap', key: 'mouse left', x: 0.8256, y: 0.721, size: 0.06, mode: 'hold', label: 'Fire' },
      { type: 'tap', key: 'space', x: 0.9, y: 0.55, size: 0.05, label: 'Jump' },
      { type: 'tap', key: 'c', x: 0.86, y: 0.88, size: 0.05, label: 'Crouch' },
      { type: 'tap', key: 'r', x: 0.74, y: 0.88, size: 0.045, label: 'Reload' },
      { type: 'macro', key: 'mouse 5', x: 0.5919, y: 0.6131, steps: [{ tap: [0.8695, 0.1775] }], label: 'Sniper scope' },
    ],
  };
  const labels = { 'left ctrl': 'LCTRL', 'left alt': 'LALT', f6: 'F6', 'mouse left': 'LMB', space: 'SPACE', c: 'C', r: 'R', w: 'W', a: 'A', s: 'S', d: 'D', 'mouse 5': 'M5' };
  const state = () => ({
    t: 'state', play: q.get('edit') !== '1', fullView: false, focused: true,
    link: connected
      ? { state: 'connected', status: 'Connected', device: 'Redmi Note 12 Pro (22101316UP) \u00b7 Android 14', display: [2400, 1080, 3], rtt: 1.3, buffer: 1.0, bufferMax: 1.0, late: 170, touches: 28279, demo: false, otherAdb: [], cursorFailed: false, touchEngine: 'off (injection)' }
      : { state: 'waiting', status: 'Plug the phone in with USB', device: null, display: null, rtt: null, buffer: null, bufferMax: null, late: 0, touches: 0, demo: false, otherAdb: [], cursorFailed: false, touchEngine: '' },
    engine: { enabled: true, look: connected, captured: connected, freeHold: false, lock: connected, cursorOn: false, grab: 'free', fingers: connected ? [[0.58, 0.6, 'Camera'], [0.1759, 0.7879, 'Move']] : [], held: connected ? ['w'] : [], recording: false, testing: false, capturing: false, native: true },
    mirror: { state: 'off', fps: null, decoder: null, error: null, showing: false, hwdec: true },
    fg: connected ? 'com.example.shooter' : null, fgName: connected ? 'Space Shooter' : null, dirty: false,
    mouse: { hz: connected ? 1000 : null, max: 1000 },
  });
  const health = {
    t: 'health', health: {
      lines: [{ label: 'Phone link', value: 'USB \u00b7 1.3 ms', level: 'good' }, { label: 'Phone', value: '38.0 \u00b0C \u00b7 thermal normal (from the phone)', level: 'good' }, { label: 'Power plan', value: 'Turbo', level: 'good' }],
      notes: [], warnings: [], laptopWarn: false, performancePlan: null, pythonRunning: false,
    },
  };
  // the PLAN example, with a minute of history around it
  let hist = [];
  for (let i = 0; i < 120; i++) hist.push(Math.round((59 + 2.2 * Math.sin(i / 9) + ((i * 37) % 11) / 5 + (i === 84 ? 6 : 0)) * 10) / 10);
  let tick = 0;
  function xray() {
    if (!connected) return { t: 'xray', ok: false, why: 'No phone connected' };
    tick++;
    const j = Math.sin(tick * 1.7) * 0.6;
    const stages = [
      { id: 'input', label: 'Mouse to PC', ms: 0.5, kind: 'est', hint: '1000 Hz mouse: half a poll on average' },
      { id: 'pc', label: 'PhoneKey on the PC', ms: 0.3, p95: 0.9, kind: 'meas' },
      { id: 'slot', label: 'Camera send slot', ms: 1.0, kind: 'est', hint: '500 camera updates a second: half a slot on average' },
      { id: 'usb', label: 'USB to the phone', ms: 0.65, p95: 1.4, kind: 'meas' },
      { id: 'buffer', label: 'Smoothing buffer', ms: 1.0, kind: 'meas' },
      { id: 'deliver', label: 'Android to the game', ms: 0.3, kind: 'est' },
      { id: 'wait', label: 'Game waits for its next update', ms: 16.7, kind: 'est', hint: 'The camera reads input in a 30 Hz rhythm: half a period on average' },
      { id: 'frame', label: 'Game draws the frame', ms: Math.round((16.5 + j) * 10) / 10, kind: 'meas' },
      { id: 'queue', label: 'Screen queue', ms: Math.round((19.0 - j) * 10) / 10, kind: 'meas' },
      { id: 'scan', label: 'Screen refresh', ms: 4.2, kind: 'est', hint: '120 Hz: half a refresh on average' },
    ];
    const total = Math.round(stages.reduce((a, s) => a + s.ms, 0) * 10) / 10;
    hist = hist.slice(1).concat(total);
    return {
      t: 'xray', ok: true, stages, total,
      game: { fps: 60.4, p50: 16.5, p95: 20.1, jank: 2.1, refresh: 120, queue: 19.0, gpu: 3.0, layer: 'SurfaceView[com.example.shooter/com.example.shooter.game.GameActivity](BLAST)#0' },
      link: { rtt: 1.3, rttP99: 2.7, latePct: 2.9, stalls: 1, buffer: 1.0, auto: settings.auto_buffer },
      phone: { thermal: 0, temp: 38.0, battery: 48, cpuTemp: null },
      camera: { down: true, dist: 312, gameGain: 3.54, netGain: 1.2, relands: 17 },
      worst: { id: 'queue', text: 'The screen queue holds each game frame 19 ms before the screen shows it. That is the phone\u2019s compositor at 120 Hz; at 60 Hz it would be about 48 ms, so keep Fast display on.' },
      tips: [
        { text: '2.9 % of touches arrived after their slot. Auto buffer keeps late touches near 1 % with the least delay.', action: { op: 'set', key: 'auto_buffer', value: true } },
        { text: 'Even turns adds about 8 ms to every camera move. Turn it off if flicks feel late.', action: { op: 'set', key: 'even_turns', value: false } },
      ],
      history: hist.slice(),
    };
  }
  const last = {
    version: '28.0', start: '2026-11-28 16:18:45', end: '2026-11-28 16:27:42', minutes: 8.95, profile: 'shooter', game: 'com.example.shooter',
    fps: { avg: 60.2, low1: 45.1 }, frameP95: 20.1, jankPct: 2.0, refresh120Pct: 99.0, rtt: { median: 1.3, p99: 2.8, max: 51.0 }, stalls: 1, latePct: 2.9, touches: 28279,
    e2e: { median: 58.0, p95: 66.0 }, phone: { tempStart: 36.0, tempEnd: 38.5, tempMax: 38.5, thermalMax: 0, batteryStart: 50, batteryEnd: 47 },
    quickCtrlPerMin: 6.1, blackboxes: 0, mouseHz: 125, verdict: 'Smooth. 1 USB stall (51 ms). Late touches 2.9 %: Auto buffer would cut them.', file: 'sessions\\2026-11-28_16-18-45.json',
  };
  const older = [
    { ...last, start: '2026-11-28 11:02:10', end: '2026-11-28 11:24:31', minutes: 22.35, fps: { avg: 52.4, low1: 31.0 }, latePct: 4.8, stalls: 4, e2e: { median: 71.0, p95: 90.0 }, phone: { ...last.phone, thermalMax: 2, tempMax: 43.1 }, verdict: 'Choppy at times: the phone got warm (43 \u00b0C) and the game fell to 52 fps. 4 USB stalls.', file: 'sessions\\2026-11-28_11-02-10.json' },
    { ...last, start: '2026-11-27 16:18:02', end: '2026-11-27 16:27:12', minutes: 9.17, verdict: 'Smooth. Late touches 3.1 %.', file: 'sessions\\2026-11-27_16-18-02.json' },
    { ...last, start: '2026-11-26 21:42:30', end: '2026-11-26 21:48:55', minutes: 6.42, e2e: { median: 87.0, p95: 101.0 }, verdict: 'Slow screen: HyperOS held the display at 60 Hz for 70 % of the session.', refresh120Pct: 30, file: 'sessions\\2026-11-26_21-42-30.json' },
  ];
  const session = scene === 'fresh' ? { t: 'session', last: null, recent: [] } : { t: 'session', last, recent: [last, ...older] };

  // ---------------------------------------------------------------- the fake app
  const send = m => setTimeout(() => window.pk && window.pk.recv(JSON.parse(JSON.stringify(m))), 0);
  window.ipc = {
    postMessage(text) {
      const m = JSON.parse(text);
      switch (m.op) {
        case 'ready':
          send({ t: 'init', version: '32.0', versionText: 'PhoneKey 32.0 (harness)', settings, play: q.get('edit') !== '1', hotkeys: { help: 'F1', mode: 'F2', screenshot: 'F5', mirror: 'F7', pause: 'F8', record: 'F9', full: 'F11', blackbox: 'F10' }, androidKeys: ['back', 'home', 'recents'], root: 'C:\\pk' });
          send({ t: 'profiles', list: [{ id: 'shooter', name: profile.name, controls: profile.controls.length, package: 'com.example.shooter' }], current: 'shooter' });
          send({ t: 'profile', id: 'shooter', data: profile, dirty: false, labels, package: 'com.example.shooter' });
          send(session);
          send(state());
          send(health);
          // shot=1: a screenshot of the phone (ui-dev/make_scene.py draws one; shoot_docs.sh puts it at ui\shot.png while it runs)
          if (q.get('shot') === '1') send({ t: 'shot', n: 1 });
          if (scene !== 'fresh') { send(xray()); setInterval(() => send(xray()), 500); }
          if (q.get('modal') === 'news') setTimeout(() => document.querySelector('.news .btnrow .btn:last-child')?.click(), 300);
          if (q.get('bb') === '1') setTimeout(() => import(new URL('blackbox.js', document.baseURI).href).then(b => b.openBlackBox()).catch(e => showLog(`bb: ${e}`)), 300);
          if (q.get('scroll')) setTimeout(() => { document.getElementById('dockBody').scrollTop = Number(q.get('scroll')); }, 600);
          break;
        case 'set':
          settings[m.key] = m.value;
          send({ t: 'settings', settings });
          break;
        case 'log':
          showLog(`log: ${m.text}`);
          break;
        case 'bb.list':
          send({ t: 'bbList', files: [] });
          break;
        default:
          console.log('ipc', m);
      }
    },
  };

  // ---------------------------------------------------------------- load the real page
  fetch('index.html').then(r => r.text()).then(html => {
    const doc = new DOMParser().parseFromString(html, 'text/html');
    for (const l of doc.querySelectorAll('head link[rel=stylesheet]')) document.head.append(Object.assign(document.createElement('link'), { rel: 'stylesheet', href: l.getAttribute('href') }));
    const scripts = [...doc.body.querySelectorAll('script')];
    scripts.forEach(s => s.remove());
    document.body.className = doc.body.className;
    document.body.prepend(...doc.body.childNodes);
    const guard = scripts.find(s => !s.src);
    if (!guard) showLog('harness: index.html has no boot guard');
    else {
      // headless Edge runs timers in virtual time while modules still load in real time, so the guard's 4 s would
      // fire before app.js runs; the harness stretches it (the real page keeps 4 s, served from memory)
      const g = document.createElement('script');
      g.textContent = guard.textContent.replace(/\}, 4000\);/, '}, 60000);');
      if (g.textContent === guard.textContent) showLog('harness: the boot guard changed shape (4000 ms timer not found)');
      document.body.append(g);
    }
    const mod = document.createElement('script');
    mod.type = 'module';
    mod.src = 'app.js';
    document.body.append(mod);
  }).catch(e => showLog(`harness: ${e}`));
})();
