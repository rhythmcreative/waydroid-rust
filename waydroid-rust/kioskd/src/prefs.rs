//! First-run defaults for Kiosk Satellite. Applied once: afterwards whatever
//! the user chooses in the app is respected.

use crate::config::{self, PACKAGE};
use std::fs;

const STAMP: &str = "app_defaults";
const DEFAULTS: &[(&str, &str, &str)] = &[
    ("string", "flutter.ks.audio.mic_capture_mode", "voice_recognition"),
    ("boolean", "flutter.ks.voice.stop_word", "false"),
    ("boolean", "flutter.ks.voice.noise_gate", "true"),
    ("string", "flutter.ks.voice.wake_word_sensitivity", "moderately"),
];

/// Must be called while the app is not running, since it rewrites the file.
pub fn apply_defaults() {
    if config::stamp_matches(STAMP, "1") {
        return;
    }
    let path =
        format!("/root/.local/share/waydroid/data/data/{PACKAGE}/shared_prefs/FlutterSharedPreferences.xml");
    // Absent until the app has run once; retried on the next start.
    let Ok(old) = fs::read_to_string(&path) else { return };
    let new = DEFAULTS.iter().try_fold(old, |xml, (tag, name, value)| upsert(&xml, tag, name, value));
    match new.map(|xml| fs::write(&path, xml)) {
        Some(Ok(())) => {
            config::write_stamp(STAMP, "1");
            info!("Applied recommended voice settings");
        }
        _ => warn!("could not apply recommended voice settings"),
    }
}

/// Set one entry of an Android SharedPreferences file.
fn upsert(xml: &str, tag: &str, name: &str, value: &str) -> Option<String> {
    let entry = match tag {
        "string" => format!("<string name=\"{name}\">{value}</string>"),
        _ => format!("<{tag} name=\"{name}\" value=\"{value}\" />"),
    };
    let Some(at) = xml.find(&format!(" name=\"{name}\"")) else {
        let end = xml.rfind("</map>")?;
        return Some(format!("{}    {entry}\n{}", &xml[..end], &xml[end..]));
    };
    let start = xml[..at].rfind('<')?;
    let old_tag = &xml[start + 1..at];
    let open_end = at + xml[at..].find('>')? + 1;
    let end = if xml[..open_end].ends_with("/>") {
        open_end
    } else {
        let close = format!("</{old_tag}>");
        open_end + xml[open_end..].find(&close)? + close.len()
    };
    Some(format!("{}{entry}{}", &xml[..start], &xml[end..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = "<?xml version='1.0' encoding='utf-8' standalone='yes' ?>\n<map>\n    <string name=\"a\">old</string>\n    <boolean name=\"b\" value=\"true\" />\n</map>\n";

    #[test]
    fn replaces_existing() {
        assert!(upsert(XML, "string", "a", "new").unwrap().contains("    <string name=\"a\">new</string>\n    <boolean"));
        assert!(upsert(XML, "boolean", "b", "false").unwrap().contains("    <boolean name=\"b\" value=\"false\" />\n</map>"));
    }

    #[test]
    fn inserts_missing_and_rejects_garbage() {
        assert!(upsert(XML, "boolean", "c", "true").unwrap().ends_with("    <boolean name=\"c\" value=\"true\" />\n</map>\n"));
        assert!(upsert("", "boolean", "c", "true").is_none());
    }
}
