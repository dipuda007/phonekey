<p align="center">
  <img src="ui/icon.png" width="96" height="96" alt="PhoneKey">
</p>

<h1 align="center">PhoneKey</h1>

<p align="center">
  <b>Play your phone games with a keyboard and mouse.</b><br>
  Your phone runs the game. PhoneKey on your Windows PC turns every key press and mouse move into touches, over a USB cable.
</p>

<p align="center">
  <a href="../../releases/latest"><img alt="Download" src="https://img.shields.io/badge/download-Windows%20x64-22d3ee?style=for-the-badge"></a>
  <img alt="Platform" src="https://img.shields.io/badge/Windows-10%20%7C%2011-1b2331?style=for-the-badge">
  <img alt="Android" src="https://img.shields.io/badge/Android-8%2B-1b2331?style=for-the-badge">
  <img alt="License" src="https://img.shields.io/badge/license-MIT-1b2331?style=for-the-badge">
</p>

<p align="center">
  <img src="docs/play.png" alt="PhoneKey playing a game: the phone screen with its controls, and the side panel" width="100%">
</p>

You can play like on an emulator on your PC, **without downloading an emulator**: the game runs on your own phone, at full speed and with your own account, and PhoneKey only does the controls. No root, nothing to install on the phone by hand.

## Features

- **Keyboard and mouse controls for any game.** Put buttons, a joystick (WASD), the camera (mouse look) and macros on a screenshot of the game. Each game gets its own profile, and PhoneKey opens the right one when that game comes to the front.
- **Crosshair designer.** Nine shapes (dot, cross, cross + dot, circle, circle + dot, T, X, chevron, scope), any colour, size, thickness, centre gap, dark outline and opacity, with a live preview. Show it always, only while aiming, or never.
- **Phone cursor your way.** Show the mouse cursor on the phone or not. Arrow, dot or ring, in any colour and size.
- **Mouse rate control.** Camera updates from 250 Hz up to the fastest your mouse reports (PhoneKey measures it), or Max: every report of the mouse goes to the phone as it comes.
- **Smooth, steady aiming.** Raw mouse input (no Windows acceleration), sensitivity per axis and while firing, a long-drag fix for games that speed up long swipes, and steady sensitivity that keeps every turn the same.
- **Key hints on the phone.** Each key's name drawn on its button, so you learn a layout in one match (F4).
- **The phone screen on your PC** (optional, F7), with low delay, or keep playing on the phone itself.
- **Macros.** Taps, holds, swipes, waits and key presses in one key; record your own touches with F9.
- **Latency X-ray.** Every millisecond from your mouse to the phone's screen, a performance HUD on the phone (F3) and a short report after each session.
- **Black box.** Something felt off? Press F10 and PhoneKey saves the last 15 seconds (keys, mouse, every touch) to look at in its viewer.

## Screenshots

| Crosshair and cursor | Camera and mouse rate |
| --- | --- |
| ![Aim tab](docs/aim.png) | ![Camera tab](docs/camera.png) |
| **Layout editor** | **Latency X-ray** |
| ![Edit mode](docs/edit.png) | ![X-ray tab](docs/xray.png) |

## Get started

1. **Download** `PhoneKey-windows-x64.zip` from [Releases](../../releases/latest) and unzip it anywhere.
2. **Run `setup.bat` once.** It downloads two free tools into `tools\`: Google's Android platform-tools (adb, which talks to the phone) and [scrcpy](https://github.com/Genymobile/scrcpy) (the phone screen on the PC).
3. **On the phone, turn on USB debugging:** Settings → About phone → tap *Build number* 7 times, then Settings → Developer options → *USB debugging*. On Xiaomi, Redmi and POCO phones also turn on *USB debugging (Security settings)*.
4. **Plug the phone in** and start `PhoneKey.exe`. Tap *Allow* on the phone when it asks.
5. **Pick a profile** at the top (start with *Shooter (starter)*), open your game, press **F5** for a screenshot and **F2** to drag the buttons onto the game's own buttons. Press **F2** again to play.

Press **Left Ctrl** in the game to aim with the mouse, and again to get the cursor back.

### Shortcuts

| Key | What it does |
| --- | --- |
| F1 | Shortcuts and help |
| F2 | Play / Edit |
| F3 | Performance HUD on the phone |
| F4 | Key hints on the phone |
| F5 | Screenshot of the phone |
| F6 | Mouse lock (keeps the mouse in PhoneKey) |
| F7 | Phone screen on the PC |
| F8 | Pause / resume the controls |
| F9 | Record a macro |
| F10 | Save the last 15 seconds (black box) |
| F11 | Full view |
| Ctrl + K | Command palette |

Mouse look, free cursor and mouse lock keys are set per profile (Phone tab → *This profile's hotkeys*).

## Requirements

- Windows 10 or 11, 64-bit, with the Microsoft Edge WebView2 runtime (built into Windows 11).
- An Android phone with Android 8.0 or newer (tested on Android 9 and 14) and a USB cable that carries data.
- A mouse with a high report rate (1000 Hz) makes aiming smoother; PhoneKey shows what yours reports.

## FAQ

**Does it need root, or an app on the phone?**
No. PhoneKey copies a small helper to the phone's temporary folder (`/data/local/tmp`) over USB debugging and runs it only while PhoneKey is connected, with the rights USB debugging gives. No app is installed and nothing runs on the phone after you unplug it.

**Which games work?**
Games you play with touches. Some games want a layout per screen (driving, menus): make a second profile and switch with the profile button, or let PhoneKey pick it when the game comes to the front.

**Is it allowed in my game?**
That depends on the game. PhoneKey turns your own key presses into touches, one for one; it never aims, fires or controls recoil for you. Some games do not allow keyboard and mouse in ranked matches: read the rules of the games you play.

**Does PhoneKey send anything over the internet?**
No. There is no account and no telemetry. Two optional things go online only when you ask: `setup.bat` downloads adb and scrcpy, and *Ask Claude* in the black box viewer sends a recording summary to Anthropic's API with your own API key.

**Where are my profiles and settings?**
Next to `PhoneKey.exe`: `profiles\` (one JSON file per game, easy to share), `settings_v32.json`, and `phonekey-v32.log` for troubleshooting.

## 32 versions before this one

This repository starts at v32, but PhoneKey is not new. Before it there were **32 numbered versions (v0 to v31)** and **48 builds** in total, counting point releases such as v25.1 to v25.6 and the separate Rust builds of v20 to v22. **v32 is the 49th build.** Work started on 25 September 2026 and v32 came out on 11 December 2026, about 11 weeks later.

| When (2026) | Versions | What happened |
| --- | --- | --- |
| 27–28 Sep | v0 – v15 | The first app, in Python: joystick, mouse look, taps, macros and key combos. v2 added a native raw-mouse reader (mouse to touch in 0.26 ms instead of 2.5 ms). |
| 1 Oct | v16 – v19 | Frame-aligned touch timing (about 5 ms less camera lag); the phone helper built into the exe. |
| 6–9 Oct | v20, v20 Rust, v21, v22 | The whole PC app rewritten in Rust and checked against the Python one on 18,391 touches (identical output). Key-press smoothing and the Health panel (v21), a new interface (v22). |
| 5–10 Nov | v23, v24 | Input moved to its own thread, new WebView2 interface (v23). The camera lag measured and removed (v24). |
| 19 Nov | v25 – v25.6 | Fixes from a full code review, then six more releases in one day chasing one bug: the joystick following the mouse. |
| 26 Nov | v26 – v27.1 | Glitch watch and the black box recorder; an experimental virtual touchscreen engine. |
| 28–30 Nov | v28 – v31 | Latency X-ray and phone HUD (v28), smooth turns (v29), camera and key-hint experiments (v30), steady sensitivity (v30.3), promoted to v31. |
| 11 Dec | **v32** | This repository: crosshair designer, phone cursor options, mouse rate control, starter profiles, key hints. |

### Why it took so long

- **The hard part was the feel, not the features.** Aiming with a mouse has to feel exactly like a thumb on the screen, and for a long time it didn't. In v24, measurements showed the causes were outside PhoneKey's own camera maths, which is why versions 1 to 23 could not fix it by tuning. The phone dropped its display to 60 Hz while the game ran (the wait for each frame went from 48 ms to 19 ms once fixed). Android also handed touch movement to the game in uneven bundles, one per frame (unevenness of a steady turn went from about 25% to 12%). Finding this took measuring tools built just for it.
- **It was written twice.** v0 to v20 were Python. In October the whole PC app was rewritten in Rust (six crates, 360 tests). It only replaced the Python version after giving the same touches, one for one, on 18,391 touches of scripted play.
- **Three programs in three languages.** A Rust app on Windows, a Java helper on the phone (Android only runs Java there) and an HTML/JS interface. They talk over a custom binary protocol on a USB cable, and a few milliseconds of delay anywhere can be felt.
- **Every change had to be played.** Tests catch logic bugs, but whether a turn feels right only shows in a real match on a real phone. Many fixes were tried and taken back. On 19 November alone there were seven releases (v25 to v25.6), and several were undone in the next one because they did not work or made things worse.
- **Phones are all different.** HyperOS lowers the refresh rate behind the game's back. Xiaomi phones need an extra USB debugging switch. On the test phone, one of the two routes for the virtual touchscreen (v27) could not work because its kernel lacks multitouch HID support.
- **Some "bugs" were not in the app.** "v20 is laggy" turned out to be the laptop in Silent power mode plus a choked USB link. That led to the Health panel (v21) and the latency X-ray (v28), which show where every millisecond goes.

## Build from source

PhoneKey is a Rust app with a WebView2 interface, plus a small Java helper that runs on the phone.

```bat
:: the PC app (Rust stable, MSVC toolchain)
cargo build --release
:: -> target\release\PhoneKey.exe   (the phone helper bin\phonekey-server.jar is built into the exe)

:: the phone helper, after changing server\src (needs JDK 17+ and Python 3; downloads android.jar and D8 once)
python server\build.py

:: tests
cargo test --workspace
python server\test_jvm.py
bash ui-dev/check.sh
```

| Folder | What is in it |
| --- | --- |
| `app/` | The Windows app: window, WebView2 UI host, settings, the input engine thread |
| `crates/pk-mapper/` | Keys and mouse to touches: joystick, camera, taps, macros |
| `crates/pk-link/` | The USB link to the phone helper and its binary protocol |
| `crates/pk-win/` | Raw input, mouse lock, the mirror window |
| `crates/pk-base/`, `crates/pk-sys/` | Shared pieces: paths, adb, profiles, health checks |
| `server/` | The phone helper (Java, run with `app_process`): touch injection and the phone overlays |
| `ui/` | The interface (plain ES modules, no build step) |
| `ui-dev/` | A browser harness for the interface, used for checks and the screenshots |
| `profiles/` | The starter profiles |

## License

[MIT](LICENSE). PhoneKey does not ship adb or scrcpy: `setup.bat` downloads them from their makers (Android SDK terms; scrcpy is Apache-2.0).
