//! Demo of pk-win: a window with shapes, text and an alpha overlay at 60 fps.
//!
//!   cargo run -p pk-win --example demo --release
//!   keys: R relative mode on/off, G cursor grab on/off, T text input on/off, Esc quits
//!   options: --frames N (quit after N frames), --shot FILE.png (save the last frame as PNG at the end)
//!
//! Events are printed to the console (mouse motion only every 20th).

use std::time::{Duration, Instant};

use pk_win::canvas::{Anchor, Canvas, Color, Font, Rect};
use pk_win::window::{Cursor, Event, Window};

const BG: (u8, u8, u8) = (15, 17, 23);
const PANEL: (u8, u8, u8) = (22, 25, 32);
const CARD: (u8, u8, u8) = (33, 37, 47);
const CARD_HOVER: (u8, u8, u8) = (44, 49, 62);
const BORDER: (u8, u8, u8) = (55, 61, 77);
const TEXT: (u8, u8, u8) = (228, 232, 240);
const MUTED: (u8, u8, u8) = (142, 150, 167);
const ACCENT: (u8, u8, u8) = (86, 156, 255);
const GOOD: (u8, u8, u8) = (72, 199, 120);
const WARN: (u8, u8, u8) = (240, 184, 64);

/// A small yellow arrow like the one app.py makes.
fn yellow_cursor() -> Result<Cursor, String> {
    const ARROW: [(f32, f32); 7] =
        [(0.0, 0.0), (0.0, 17.0), (4.0, 13.5), (7.0, 20.0), (9.8, 18.8), (7.0, 12.4), (12.2, 12.4)];
    let k = 0.9;
    let (w, h) = ((13.0 * k) as i32 + 3, (21.0 * k) as i32 + 3);
    let mut c = Canvas::new(w, h);
    let pts: Vec<(f32, f32)> = ARROW.iter().map(|(x, y)| (1.0 + x * k, 1.0 + y * k)).collect();
    c.polygon(&pts, (255, 210, 31), 0);
    c.polygon(&pts, (26, 26, 26), 1);
    Cursor::from_canvas(&c, 1, 1)
}

struct Args {
    frames: Option<u32>,
    shot: Option<String>,
}

fn parse_args() -> Args {
    let mut a = Args { frames: None, shot: None };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--frames" => a.frames = it.next().and_then(|v| v.parse().ok()),
            "--shot" => a.shot = it.next(),
            _ => {}
        }
    }
    a
}

fn main() {
    let args = parse_args();
    let scale = pk_win::dpi::enable_dpi_awareness();
    let (dw, dh) = pk_win::window::desktop_size();
    let (w, h) = (((1100.0 * scale) as i32).min(dw - 40), ((700.0 * scale) as i32).min(dh - 80));
    let win = Window::create("pk-win demo", w, h).expect("window");
    let px = |v: f64| (v * scale).round() as i32;
    let text = Font::load(px(13.0) as u32, false);
    let bold = Font::load(px(13.0) as u32, true);
    let title = Font::load(px(20.0) as u32, true);
    let small = Font::load(px(11.0) as u32, true);
    println!("window {}x{} hwnd {:#x} scale {scale} desktop {dw}x{dh}", win.size().0, win.size().1, win.hwnd());
    println!("keys: R relative mode, G grab, T text input, Esc quit");

    let yellow = yellow_cursor().ok();
    if let Some(c) = &yellow {
        win.set_cursor(c);
    }
    let mut canvas = Canvas::new(win.size().0, win.size().1);
    let mut overlay = Canvas::new(1, 1);
    let mut log_lines: Vec<String> = Vec::new();
    let mut typed = String::new();
    let mut moves = 0u64;
    let (mut mx, mut my) = win.mouse_pos();
    let mut rel_total = (0i64, 0i64);
    let start = Instant::now();
    let mut next_frame = Instant::now();
    let mut frames = 0u32;
    let (mut draw_ms, mut present_ms, mut stat_t, mut stat_n) = (0.0f64, 0.0f64, Instant::now(), 0u32);
    let mut running = true;

    while running {
        let wait = next_frame.saturating_duration_since(Instant::now()).as_millis() as u32;
        for e in win.wait_events(wait) {
            let mut note = |s: String| {
                println!("{s}");
                log_lines.push(s);
                if log_lines.len() > 14 {
                    log_lines.remove(0);
                }
            };
            match e {
                Event::Quit => running = false,
                Event::KeyDown { vk, scan, extended, repeat, mods } => {
                    note(format!("KeyDown vk={vk:#04x} scan={scan:#04x} ext={extended} repeat={repeat} mods={:#x}", mods.0));
                    match vk {
                        0x1B => running = false,
                        0x52 => {
                            let on = !win.relative_mode();
                            win.set_cursor_visible(!on);
                            win.set_relative_mode(on);
                            win.mouse_rel();
                            note(format!("relative mode {}", if win.relative_mode() { "ON" } else { "off" }));
                        }
                        0x47 => {
                            win.set_grab(!win.grab());
                            note(format!("grab {}", win.grab()));
                        }
                        0x54 => {
                            if typed.is_empty() {
                                win.start_text_input();
                            } else {
                                win.stop_text_input();
                                typed.clear();
                            }
                            typed.push('_');
                            note("text input toggled".into());
                        }
                        _ => {}
                    }
                }
                Event::KeyUp { vk, scan, extended, .. } => note(format!("KeyUp vk={vk:#04x} scan={scan:#04x} ext={extended}")),
                Event::TextInput(s) => {
                    typed.pop();
                    typed.push_str(&s);
                    typed.push('_');
                    note(format!("TextInput {s:?}"));
                }
                Event::MouseMotion { x, y, dx, dy } => {
                    moves += 1;
                    mx = x;
                    my = y;
                    rel_total.0 += dx as i64;
                    rel_total.1 += dy as i64;
                    if moves.is_multiple_of(20) {
                        println!("MouseMotion x={x} y={y} dx={dx} dy={dy} (every 20th)");
                    }
                }
                Event::MouseButtonDown { x, y, button } => note(format!("MouseButtonDown {button} at {x},{y}")),
                Event::MouseButtonUp { x, y, button } => note(format!("MouseButtonUp {button} at {x},{y}")),
                Event::MouseWheel { x, y } => note(format!("MouseWheel {x},{y}")),
                Event::FocusGained => note("FocusGained".into()),
                Event::FocusLost => note("FocusLost".into()),
                Event::Resized { w, h } => {
                    note(format!("Resized {w}x{h}"));
                    canvas.resize(w, h);
                }
                Event::Moved => {}
                Event::DropFile(p) => note(format!("DropFile {}", p.display())),
            }
        }
        if Instant::now() < next_frame {
            continue;
        }
        next_frame += Duration::from_micros(16_667);
        if next_frame < Instant::now() {
            next_frame = Instant::now() + Duration::from_micros(16_667);
        }
        if !win.relative_mode() {
            let (x, y) = win.mouse_pos();
            mx = x;
            my = y;
        }

        let t0 = Instant::now();
        let t = start.elapsed().as_secs_f32();
        let (cw, ch) = canvas.size();
        canvas.clear(BG);
        // sidebar
        let sw = px(300.0).min(cw / 2);
        let side = Rect::new(cw - sw, 0, sw, ch);
        canvas.rect(side, PANEL, 0, 0);
        canvas.line(side.topleft().into_f(), side.bottomleft().into_f(), BORDER, px(1.0).max(1));
        canvas.set_clip(Some(side));
        let pad = px(16.0);
        let mut y = pad;
        canvas.text(&title, "pk-win demo", side.x + pad, y, TEXT);
        let pill = Rect::anchored(Anchor::MidRight, (side.right() - pad, y + px(12.0)), px(64.0), px(26.0));
        canvas.rect(pill, GOOD, 0, px(13.0));
        canvas.text_anchored(&small, if win.relative_mode() { "REL" } else { "PLAY" }, Anchor::Center, pill.center(), (15, 17, 23));
        y += px(44.0);
        for (i, label) in ["Mouse look", "Phone cursor", "Mirror", "Edit mode", "Settings"].iter().enumerate() {
            let r = Rect::new(side.x + pad, y, sw - 2 * pad, px(30.0));
            let hover = r.contains(mx, my);
            canvas.rect(r, if hover { CARD_HOVER } else { CARD }, 0, px(6.0));
            canvas.rect(r, if i == 0 { ACCENT } else { BORDER }, px(1.0).max(1), px(6.0));
            canvas.text_anchored(&bold, label, Anchor::Center, r.center(), TEXT);
            y += px(36.0);
        }
        y += px(8.0);
        canvas.text(&small, "EVENTS", side.x + pad, y, ACCENT);
        y += px(18.0);
        for l in &log_lines {
            canvas.text(&text, l, side.x + pad, y, MUTED);
            y += text.linesize();
        }
        canvas.set_clip(None);

        // preview area with a grid, controls on an alpha overlay
        let area = Rect::new(px(20.0), px(52.0), cw - sw - px(40.0), ch - px(52.0) - px(56.0));
        canvas.rect(area.inflate(2, 2), BORDER, 1, px(4.0));
        canvas.rect(area, (26, 29, 37), 0, 0);
        let step = px(40.0).max(8);
        let mut gx = step;
        while gx < area.w {
            canvas.line(((area.x + gx) as f32, area.y as f32), ((area.x + gx) as f32, (area.bottom() - 1) as f32), (34, 38, 48), 1);
            gx += step;
        }
        let mut gy = step;
        while gy < area.h {
            canvas.line((area.x as f32, (area.y + gy) as f32), ((area.right() - 1) as f32, (area.y + gy) as f32), (34, 38, 48), 1);
            gy += step;
        }
        if overlay.size() != (area.w, area.h) {
            overlay = Canvas::new(area.w, area.h);
        }
        overlay.clear(Color::TRANSPARENT);
        let (ow, oh) = (area.w as f32, area.h as f32);
        for i in 0..6 {
            let a = t * 0.6 + i as f32;
            let (cx, cy) = (ow * (0.25 + 0.12 * i as f32), oh * (0.5 + 0.3 * a.sin()));
            let r = px(26.0) as f32 + 6.0 * (i as f32);
            let col = [(86u8, 156u8, 255u8), (96, 214, 150), (255, 146, 86), (186, 140, 255), (255, 110, 170), (240, 184, 64)][i];
            overlay.circle((cx, cy), r, (col.0, col.1, col.2, 70), 0);
            overlay.circle((cx, cy), r, (col.0, col.1, col.2, 230), 2);
            overlay.text_anchored(&bold, &format!("{}", i + 1), Anchor::Center, (cx as i32, cy as i32), (255, 255, 255));
        }
        let kr = Rect::anchored(Anchor::Center, ((ow * 0.5) as i32, (oh * 0.18) as i32), px(84.0), px(34.0));
        overlay.rect(kr, (255, 110, 170, 100), 0, px(8.0));
        overlay.rect(kr, (255, 110, 170, 230), 2, px(8.0));
        overlay.text_anchored(&small, "MACRO", Anchor::Center, (kr.centerx(), kr.centery() - px(7.0)), (255, 255, 255));
        overlay.text_anchored(&small, "F", Anchor::Center, (kr.centerx(), kr.centery() + px(8.0)), (255, 225, 240));
        let path: Vec<(f32, f32)> = (0..40).map(|i| (ow * 0.1 + i as f32 * ow * 0.02, oh * 0.8 - (i as f32 * 0.4 + t).sin() * 40.0)).collect();
        overlay.lines(&path, false, (96, 214, 150, 180), px(2.0).max(1));
        overlay.polygon(&[(ow * 0.8, oh * 0.7), (ow * 0.8 + 40.0, oh * 0.7 + 12.0), (ow * 0.8, oh * 0.7 + 24.0)], (255, 212, 72, 240), 0);
        canvas.blit_canvas(&overlay, area.x, area.y);

        // banner, toast-like card and the typed text
        canvas.text_anchored(&bold, "Mouse look (R): hidden cursor, deltas from the warp mode", Anchor::Center, (area.centerx(), area.y / 2), ACCENT);
        let msg = format!("mouse {mx},{my}  relative total {},{}  motion events {moves}", rel_total.0, rel_total.1);
        let tr = Rect::anchored(Anchor::MidBottom, (area.centerx(), ch - px(22.0)), bold.size(&msg).0, bold.height());
        let bg = tr.inflate(px(24.0), px(12.0));
        canvas.rect(bg, PANEL, 0, px(8.0));
        canvas.rect(bg, BORDER, 1, px(8.0));
        canvas.text(&bold, &msg, tr.x, tr.y, WARN);
        if !typed.is_empty() {
            canvas.text(&text, &format!("typed: {typed}"), area.x + 8, area.y + 8, TEXT);
        }
        // a crosshair at the (virtual) cursor in relative mode
        if win.relative_mode() {
            canvas.line(((mx - 10) as f32, my as f32), ((mx + 10) as f32, my as f32), GOOD, 2);
            canvas.line((mx as f32, (my - 10) as f32), (mx as f32, (my + 10) as f32), GOOD, 2);
        }
        let d = t0.elapsed().as_secs_f64() * 1000.0;
        let t1 = Instant::now();
        win.present(&canvas);
        let p = t1.elapsed().as_secs_f64() * 1000.0;
        draw_ms += d;
        present_ms += p;
        stat_n += 1;
        frames += 1;
        if stat_t.elapsed() > Duration::from_secs(2) {
            println!("{stat_n} frames: draw {:.2} ms, present {:.2} ms (average)", draw_ms / stat_n as f64, present_ms / stat_n as f64);
            draw_ms = 0.0;
            present_ms = 0.0;
            stat_n = 0;
            stat_t = Instant::now();
        }
        if args.frames.is_some_and(|n| frames >= n) {
            running = false;
        }
    }
    if let Some(path) = &args.shot {
        match canvas.to_png() {
            Ok(png) => {
                std::fs::write(path, png).expect("write screenshot");
                println!("saved {path}");
            }
            Err(e) => println!("cannot save the screenshot: {e}"),
        }
    }
    win.set_relative_mode(false);
    win.set_grab(false);
    println!("done: {frames} frames in {:.1} s", start.elapsed().as_secs_f64());
}

/// (i32, i32) -> (f32, f32) for line ends.
trait IntoF {
    fn into_f(self) -> (f32, f32);
}
impl IntoF for (i32, i32) {
    fn into_f(self) -> (f32, f32) {
        (self.0 as f32, self.1 as f32)
    }
}
