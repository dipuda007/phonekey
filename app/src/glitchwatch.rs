//! Glitch watch (v26): saves the black box by itself when the tester does their own "fix the glitch" gesture.
//!
//! Since v25 the tester fixes the joystick glitch (the mouse drives the stick instead of the camera) by pressing the
//! look toggle key (Left Ctrl) twice quickly: mouse look off, then on again within about 0.2 s. They rarely remember
//! F10 in a fight, so the evidence was lost. Here a quick off/on pair schedules a save of the last
//! `AUTO_SECONDS` one second later (so the file also shows how play went on after the fix), into `blackbox\auto\`,
//! which keeps the newest `KEEP_FILES` files. The F10 files in `blackbox\` are never touched.
//!
//! A quick pair is not proof of a glitch (the tester also double-taps for a fresh camera); the analyzer
//! (`analyze.rs`) says what the file shows.

/// Off and on again within this long counts as the gesture (the tester's pairs in the logs: 150 to 210 ms).
pub const PAIR_SECONDS: f64 = 0.45;
/// The save happens this long after the pair, so the file has the fix too.
pub const AFTER_SECONDS: f64 = 1.0;
/// At most one automatic file per this long (the tester sometimes taps the pair 4 to 6 times a minute).
pub const COOLDOWN_SECONDS: f64 = 20.0;
/// What an automatic file covers (the ring keeps 30 s).
pub const AUTO_SECONDS: f64 = 16.0;
/// Newest automatic files kept in `blackbox\auto\` (about 150 KB each).
pub const KEEP_FILES: usize = 60;
/// The subfolder of `blackbox\`.
pub const SUBDIR: &str = "auto";

#[derive(Debug, Default)]
pub struct GlitchWatch {
    /// when mouse look went off (by the look toggle), if it is still off
    off_at: Option<f64>,
    /// a save is due at this time
    due_at: Option<f64>,
    /// when the last save was scheduled
    last: Option<f64>,
    /// quick pairs seen (also those inside the cooldown)
    pub pairs: u64,
}

impl GlitchWatch {
    /// Mouse look (the look-mode switch, not capture) turned `on` or off at `now`. Returns true when this completes
    /// a quick pair that schedules a save.
    pub fn look_changed(&mut self, on: bool, now: f64) -> bool {
        if !on {
            self.off_at = Some(now);
            return false;
        }
        let Some(off) = self.off_at.take() else { return false };
        if now - off > PAIR_SECONDS {
            return false;
        }
        self.pairs += 1;
        if self.due_at.is_some() || self.last.is_some_and(|l| now - l < COOLDOWN_SECONDS) {
            return false;
        }
        self.last = Some(now);
        self.due_at = Some(now + AFTER_SECONDS);
        true
    }

    /// True once when the scheduled save is due.
    pub fn due(&mut self, now: f64) -> bool {
        match self.due_at {
            Some(t) if now >= t => {
                self.due_at = None;
                true
            }
            _ => false,
        }
    }

    /// Forget a half-seen pair (play stopped, focus lost).
    pub fn reset(&mut self) {
        self.off_at = None;
    }
}

/// Delete the oldest `.json` files in `dir` beyond `keep` (names sort by time: "YYYY-MM-DD_HH-MM-SS...").
pub fn prune(dir: &std::path::Path, keep: usize) -> usize {
    let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
    let mut files: Vec<_> = rd
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    if files.len() <= keep {
        return 0;
    }
    files.sort();
    let extra = files.len() - keep;
    let mut n = 0;
    for p in &files[..extra] {
        if std::fs::remove_file(p).is_ok() {
            n += 1;
            let _ = std::fs::remove_file(p.with_extension("summary.txt"));
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quick_off_on_pair_schedules_one_save_a_second_later() {
        let mut g = GlitchWatch::default();
        assert!(!g.look_changed(false, 10.0));
        assert!(g.look_changed(true, 10.19));
        assert!(!g.due(10.5));
        assert!(g.due(11.2));
        assert!(!g.due(11.3), "only once");
        assert_eq!(g.pairs, 1);
    }

    #[test]
    fn a_slow_pair_is_not_the_gesture() {
        let mut g = GlitchWatch::default();
        g.look_changed(false, 10.0);
        assert!(!g.look_changed(true, 10.0 + PAIR_SECONDS + 0.01));
        assert_eq!(g.pairs, 0);
        // on without an off before it (start of play) is nothing either
        assert!(!g.look_changed(true, 20.0));
    }

    #[test]
    fn pairs_inside_the_cooldown_are_counted_but_not_saved() {
        let mut g = GlitchWatch::default();
        g.look_changed(false, 0.0);
        assert!(g.look_changed(true, 0.2));
        assert!(g.due(1.3));
        g.look_changed(false, 5.0);
        assert!(!g.look_changed(true, 5.2), "inside the cooldown");
        g.look_changed(false, 21.0);
        assert!(g.look_changed(true, 21.2), "after the cooldown");
        assert_eq!(g.pairs, 3);
    }

    #[test]
    fn reset_forgets_a_half_pair() {
        let mut g = GlitchWatch::default();
        g.look_changed(false, 1.0);
        g.reset();
        assert!(!g.look_changed(true, 1.1));
    }

    #[test]
    fn prune_keeps_the_newest_files() {
        let dir = std::env::temp_dir().join(format!("pk32-prune-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..5 {
            std::fs::write(dir.join(format!("2026-11-26_10-00-0{i}_auto.json")), "{}").unwrap();
        }
        std::fs::write(dir.join("2026-11-26_10-00-00_auto.summary.txt"), "x").unwrap();
        std::fs::write(dir.join("notes.txt"), "kept").unwrap();
        assert_eq!(prune(&dir, 3), 2);
        let mut left: Vec<String> =
            std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect();
        left.sort();
        assert_eq!(
            left,
            ["2026-11-26_10-00-02_auto.json", "2026-11-26_10-00-03_auto.json", "2026-11-26_10-00-04_auto.json", "notes.txt"]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
