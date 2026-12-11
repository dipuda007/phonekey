//! Camera tuning constants shared by the mapper and the app.
//!
//! Many mobile shooters turn the camera more per finger pixel the farther a drag gets from where the finger landed,
//! so long, fast turns feel "hyper-sensitive" with a mouse. The look control's long-drag fix ("far_curve") divides
//! each sideways step by `1 + strength * distance / screen width` to undo that:
//!   "measured": the strength measured with `tools/measure_camera` on a 2400 x 1080 phone: the game turned
//!               3.24 * (1 + distance / 123 px) image px per finger px, i.e. strength 2400 / 123 = 19.5.
//!               Fire-button drags speed up the same way.
//!   "custom":   the profile's own `far_damping`.
//!   "off".

/// The strength a new long-drag fix starts with when the profile asks for a custom one.
pub const DEFAULT_FAR_DAMPING: f64 = 4.0;
/// The "measured" long-drag fix's strength (see above).
pub const MEASURED_DAMPING: f64 = 19.5;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measured_strength_matches_the_measured_law() {
        // 1 + d / 123 on a 2400 px wide screen
        assert!((MEASURED_DAMPING - 2400.0 / 123.0).abs() < 0.02);
        assert_eq!(DEFAULT_FAR_DAMPING, 4.0);
    }
}
