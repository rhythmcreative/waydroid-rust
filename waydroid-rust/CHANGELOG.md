# Changelog

## 1.0.2

- Fix choppy sound. Android now uses a small, steady audio buffer.

## 1.0.1

- Fix the screen not starting. Xwayland was missing from the image.
- Fix Android restarting over and over when its network was slow to start.
- Fix memory priorities, so background apps are closed before the kiosk.
- Say clearly in the log when Protection mode is still on.

## 1.0.0

First release under the new name. The add-on was rewritten in Rust.

- One program starts and watches everything. No more shell and Python scripts.
- Android patches are only built when the Android images change.
- The app opens first and updates are checked afterwards.
- Restarts Android if it crashes or stops responding.
- Reconnects sound and microphone when the audio server restarts.
- App settings are no longer reset on every start.
- Downloads are checked before they are installed.
