//! v28: what the app uses from the other agents' new APIs (PLAN section 3), in one place: the link agent's
//! S_FRAMES / S_PHONE / C_HUD (pk-base, pk-link) and the feel agent's `Mapper::camera_state()` (pk-mapper).
//! (It began as a stand-in while those were being written; now it only forwards to them.)

use pk_link::DeviceLink;
use pk_mapper::Mapper;

pub use pk_base::protocol::{FrameStats, HUD_TOP_CENTER, PhoneStats, TUNE_AUTO_BUFFER, TUNE_FRAMES, TUNE_PHONE_STATS};
pub use pk_mapper::CameraState;

/// The latest S_FRAMES of this connection (None: none in the last 3 s).
pub fn frames(link: &DeviceLink) -> Option<FrameStats> {
    link.frames()
}

/// The latest S_PHONE of this connection (None: none in the last 15 s).
pub fn phone_stats(link: &DeviceLink) -> Option<PhoneStats> {
    link.phone_stats()
}

/// The phone HUD: shown or hidden, corner, scale (50..=200 %) and the PC's line. Buffered until `flush()`.
pub fn hud(link: &DeviceLink, visible: bool, corner: u8, scale_pct: u8, text: &str) {
    link.hud(visible, corner, scale_pct, text);
}

/// The camera finger's state (cheap, read-only).
pub fn camera_state(m: &Mapper) -> CameraState {
    m.camera_state()
}

#[cfg(test)]
mod tests {
    use super::*;
    use pk_base::protocol::{HUD_BOTTOM_LEFT, HUD_BOTTOM_RIGHT, HUD_TOP_LEFT, HUD_TOP_RIGHT};

    #[test]
    fn the_hud_corner_bytes_match_the_settings_order() {
        // settings::HUD_CORNERS is in C_HUD byte order
        let names = crate::settings::HUD_CORNERS;
        let bytes = [HUD_TOP_LEFT, HUD_TOP_RIGHT, HUD_BOTTOM_LEFT, HUD_BOTTOM_RIGHT, HUD_TOP_CENTER];
        for (name, byte) in names.iter().zip(bytes) {
            assert_eq!(crate::settings::hud_corner_byte(name), byte, "{name}");
        }
        assert_eq!((TUNE_FRAMES, TUNE_AUTO_BUFFER, TUNE_PHONE_STATS), (8, 9, 10));
    }
}
