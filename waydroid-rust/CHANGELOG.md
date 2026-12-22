# Changelog

## 1.0.0

First release under the new name. The add-on was rewritten in Rust.

- One program starts and watches everything. No more shell and Python scripts.
- Android patches are only built when the Android images change.
- The app opens first and updates are checked afterwards.
- Restarts Android if it crashes or stops responding.
- Reconnects sound and microphone when the audio server restarts.
- App settings are no longer reset on every start.
- Downloads are checked before they are installed.
