use serde::Deserialize;

pub const PACKAGE: &str = "me.jxl.kiosk_satellite";
/// Our own persistent state (stamps, cached APK).
pub const STATE_DIR: &str = "/data/kiosk";
pub const RUN_DIR: &str = "/run/kiosk";

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Options {
    pub apk_url: String,
    pub auto_update_apk: bool,
    pub auto_launch_kiosk: bool,
    pub display_width: u32,
    pub display_height: u32,
    pub display_dpi: u32,
    pub display_orientation: String,
    pub remote_admin_port: u16,
    pub esphome_api_port: u16,
    pub esphome_advertise: bool,
    pub esphome_node_name: String,
    pub enable_camera: bool,
    pub audio_output_device: String,
    pub audio_input_device: String,
    pub audio_volume: u32,
    pub keep_alive: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            apk_url: String::new(),
            auto_update_apk: true,
            auto_launch_kiosk: true,
            display_width: 0,
            display_height: 0,
            display_dpi: 0,
            display_orientation: "auto".into(),
            remote_admin_port: 2324,
            esphome_api_port: 6056,
            esphome_advertise: true,
            esphome_node_name: "waydroid".into(),
            enable_camera: true,
            audio_output_device: "auto".into(),
            audio_input_device: "auto".into(),
            audio_volume: 80,
            keep_alive: true,
        }
    }
}

impl Options {
    pub fn load() -> Self {
        let parsed = std::fs::read_to_string("/data/options.json")
            .map_err(|e| e.to_string())
            .and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()));
        parsed.unwrap_or_else(|e| {
            warn!("cannot read add-on options ({e}), using defaults");
            Self::default()
        })
    }
}

/// Persistent "this was already done for X" markers.
pub fn stamp_matches(name: &str, value: &str) -> bool {
    std::fs::read_to_string(format!("{STATE_DIR}/{name}")).is_ok_and(|v| v.trim() == value)
}

pub fn write_stamp(name: &str, value: &str) {
    if let Err(e) = std::fs::write(format!("{STATE_DIR}/{name}"), value) {
        warn!("cannot save {name}: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_options_use_defaults() {
        let o: Options = serde_json::from_str(r#"{"audio_volume": 35, "unknown": 1}"#).unwrap();
        assert_eq!(o.audio_volume, 35);
        assert_eq!(o.remote_admin_port, 2324);
        assert!(o.keep_alive);
    }
}
