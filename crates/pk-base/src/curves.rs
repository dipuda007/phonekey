//! The long-drag curve hook of a dragged finger.
//!
//! A curve maps the total sideways mouse movement since the finger landed (and the screen width) to the finger's
//! sideways distance from its landing point. PhoneKey's own long-drag fix is the damping formula in `tuning`; no built-in
//! curve ships, but a dragged finger (`Dragger::curve`) can carry one for experiments.

/// `curve(total_mouse_px, screen_width) -> finger distance px`.
pub type CurveFn = fn(f64, f64) -> f64;
