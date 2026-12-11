//! Which Android apps count as games for automatic profile switching.

/// The home screen, the system UI and Android's own apps are never games: PhoneKey keeps the current profile
/// while one of them is in front.
pub fn not_a_game(pkg: &str) -> bool {
    pkg.contains("launcher")
        || pkg.contains("systemui")
        || pkg.ends_with(".home")
        || pkg.starts_with("com.android.")
        || pkg == "android"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_apps_are_not_games() {
        assert!(not_a_game("com.miui.home"));
        assert!(not_a_game("com.android.systemui"));
        assert!(not_a_game("com.google.android.apps.nexuslauncher"));
        assert!(!not_a_game("com.example.shooter"));
    }
}
