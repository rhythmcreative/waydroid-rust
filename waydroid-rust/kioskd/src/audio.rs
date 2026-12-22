//! PulseAudio routing and recovery.
//!
//! The server is shared with every other Home Assistant add-on, so only the
//! defaults and Waydroid's own streams are touched, never other streams.

use crate::android::{self, User};
use crate::{config::Options, proc};
use anyhow::{Context, Result};
use serde_json::Value;
use std::os::unix::fs::MetadataExt;

const SOCKET: &str = "/run/audio/pulse.sock";
const SEEED: &str = "seeed2micvoicec";

pub fn socket_id() -> Option<(u64, i64)> {
    std::fs::metadata(SOCKET).ok().map(|m| (m.ino(), m.ctime()))
}

fn pactl(args: &[&str]) -> Result<String> {
    let server = format!("unix:{SOCKET}");
    let mut argv = vec!["pactl", "--server", &server];
    argv.extend(args);
    proc::run(&argv, proc::secs(5))
}

fn list(kind: &str) -> Result<Vec<Value>> {
    let text = pactl(&["--format=json", "list", kind])?;
    serde_json::from_str(&text).with_context(|| format!("parsing pactl {kind}"))
}

#[derive(Debug, Clone, PartialEq)]
struct Device {
    name: String,
    hdmi: bool,
    voice_hat: bool,
}

impl Device {
    fn parse(v: &Value) -> Option<Self> {
        let name = v["name"].as_str()?.to_string();
        if name.ends_with(".monitor") || name == "auto_null" {
            return None;
        }
        let card = v["properties"]["alsa.card_name"].as_str().unwrap_or("").to_lowercase();
        let lname = name.to_lowercase();
        let has = |words: &[&str]| words.iter().any(|w| card.contains(w) || lname.contains(w));
        let hdmi = has(&["hdmi"]);
        Some(Self { hdmi, voice_hat: !hdmi && has(&["seeed", "respeaker", "voice"]), name })
    }
}

/// Explicit option > device chosen in the Home Assistant UI > best guess.
fn choose<'a>(devices: &'a [Device], option: &str, ha: Option<&str>, prefer_hdmi: bool) -> Option<&'a Device> {
    let hdmi = || devices.iter().find(|d| d.hdmi);
    let hat = || devices.iter().find(|d| d.voice_hat);
    match option {
        "hdmi" => hdmi(),
        "respeaker" => hat(),
        _ => None,
    }
    .or_else(|| ha.and_then(|n| devices.iter().find(|d| d.name == n)))
    .or_else(|| if prefer_hdmi { hdmi().or_else(hat) } else { hat() })
    .or_else(|| devices.first())
}

/// Audio devices picked for this add-on in the Home Assistant UI.
fn ha_selection() -> (Option<String>, Option<String>) {
    let Ok(token) = std::env::var("SUPERVISOR_TOKEN") else { return (None, None) };
    let auth = format!("Authorization: Bearer {token}");
    let info = proc::run(
        &["curl", "-fsS", "-m", "4", "-H", &auth, "http://supervisor/addons/self/info"],
        proc::secs(6),
    );
    // Do not log the error: it would include the token.
    let data: Value = info.ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let get = |k: &str| data["data"][k].as_str().filter(|s| !s.is_empty()).map(String::from);
    (get("audio_output"), get("audio_input"))
}

fn move_own_streams(kind: &str, verb: &str, target: &str) {
    for s in list(kind).unwrap_or_default() {
        if s["properties"]["application.name"] == "Waydroid" {
            let _ = pactl(&[verb, &s["index"].to_string(), target]);
        }
    }
}

/// Select devices and volumes. Needs only PulseAudio, not Android.
pub fn route(o: &Options) -> Result<()> {
    let (ha_out, ha_in) = ha_selection();
    let sinks: Vec<_> = list("sinks")?.iter().filter_map(Device::parse).collect();
    let sources: Vec<_> = list("sources")?.iter().filter_map(Device::parse).collect();

    match choose(&sinks, &o.audio_output_device, ha_out.as_deref(), true) {
        Some(d) => {
            pactl(&["set-default-sink", &d.name])?;
            pactl(&["set-sink-volume", &d.name, &format!("{}%", o.audio_volume.min(100))])?;
            move_own_streams("sink-inputs", "move-sink-input", &d.name);
            info!("Audio output: {}", d.name);
        }
        None => warn!("no audio output found"),
    }
    match choose(&sources, &o.audio_input_device, ha_in.as_deref(), false) {
        Some(d) => {
            pactl(&["set-default-source", &d.name])?;
            pactl(&["set-source-volume", &d.name, "100%"])?;
            move_own_streams("source-outputs", "move-source-output", &d.name);
            info!("Microphone: {}", d.name);
            if d.voice_hat {
                calibrate_voice_hat();
            }
        }
        None => warn!("no microphone found"),
    }
    Ok(())
}

/// The codec's default gain is almost silent and its maximum clips.
fn calibrate_voice_hat() {
    for (control, value) in [("PGA", "85"), ("Left PGA Mixer Line1L", "on"), ("Right PGA Mixer Line1R", "on")] {
        if let Err(e) = proc::run(&["amixer", "-q", "-c", SEEED, "sset", control, value], proc::secs(5)) {
            warn!("{e:#}");
        }
    }
}

pub fn wait_and_route(o: &Options) {
    if !proc::wait_for(proc::secs(30), proc::millis(250), || pactl(&["info"]).is_ok()) {
        warn!("PulseAudio is not reachable at {SOCKET}; audio starts when it comes up");
        return;
    }
    if let Err(e) = route(o) {
        warn!("audio routing: {e:#}");
    }
}

/// Waydroid bind-mounts the socket *file*, which goes stale when PulseAudio
/// restarts. Replace it by a link into the live /run/audio directory.
const RELINK: &str = "
[ -L /run/xdg/pulse/native ] && exit 0
umount /run/xdg/pulse/native
ln -sf /run/audio/pulse.sock /run/xdg/pulse/native";

pub fn link_android_socket() {
    android::try_sh(User::Root, "audio socket", RELINK, proc::secs(10));
}

pub fn set_android_volume(o: &Options) {
    let level = (o.audio_volume.min(100) * 15 + 50) / 100;
    let script: String =
        [1, 2, 3, 4, 5].iter().map(|s| format!("cmd media_session volume --stream {s} --set {level}\n")).collect();
    android::try_sh(User::Shell, "Android volume", &script, proc::secs(30));
}

/// PulseAudio restarted: Android's audio HAL keeps the dead connection and
/// stays silent forever unless it is restarted too.
pub fn recover(o: &Options) {
    info!("PulseAudio restarted, reconnecting Android audio");
    wait_and_route(o);
    link_android_socket();
    android::try_sh(
        User::Root,
        "audio restart",
        "setprop ctl.restart vendor.audio-hal; setprop ctl.restart audioserver",
        proc::secs(10),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn devices() -> Vec<Device> {
        // As reported by the Raspberry Pi 5 with a Seeed 2-mic HAT.
        let v: Value = serde_json::json!([
            {"name": "alsa_output.platform-107c701400.hdmi.hdmi-stereo", "properties": {"alsa.card_name": "vc4-hdmi-0"}},
            {"name": "alsa_output.platform-soc_107c000000_sound.stereo-fallback", "properties": {"alsa.card_name": "seeed2micvoicec"}},
            {"name": "alsa_output.usb.monitor", "properties": {}}
        ]);
        v.as_array().unwrap().iter().filter_map(Device::parse).collect()
    }

    #[test]
    fn classifies_devices_and_skips_monitors() {
        let d = devices();
        assert_eq!(d.len(), 2);
        assert!(d[0].hdmi && !d[0].voice_hat);
        assert!(d[1].voice_hat && !d[1].hdmi);
    }

    #[test]
    fn choice_priority() {
        let d = devices();
        let hat = d[1].name.clone();
        assert!(choose(&d, "auto", None, true).unwrap().hdmi);
        assert!(choose(&d, "auto", None, false).unwrap().voice_hat);
        assert!(choose(&d, "auto", Some(&hat), true).unwrap().voice_hat);
        assert!(choose(&d, "hdmi", Some(&hat), true).unwrap().hdmi);
        assert!(choose(&d[..1], "respeaker", None, true).unwrap().hdmi);
        assert!(choose(&[], "auto", None, true).is_none());
    }
}
