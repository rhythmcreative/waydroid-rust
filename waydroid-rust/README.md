# Waydroid Rust

Runs Android on the screen of your Home Assistant device and opens [Kiosk Satellite](https://github.com/jxlarrea/kiosk-satellite).

Turn off **Protection mode** and connect the screen before you start the add-on. Then open `http://<device-ip>:2324` to set up the app.

## Options

| Option | Default | Description |
|---|---|---|
| `apk_url` | empty | Install the app from this link instead of the latest release. |
| `auto_update_apk` | `true` | Look for a new app version on every start. |
| `auto_launch_kiosk` | `true` | Open Kiosk Satellite when Android is ready. |
| `keep_alive` | `true` | Open the app again if it closes. |
| `display_width`, `display_height` | `0` | Screen size in pixels. `0` uses the native size. |
| `display_dpi` | `0` | Screen density. `0` is automatic. |
| `display_orientation` | `auto` | `auto`, `portrait`, `landscape`, `reverse-portrait` or `reverse-landscape`. |
| `remote_admin_port` | `2324` | Port of the app's web page. |
| `esphome_api_port` | `6056` | Port of the app's ESPHome API. `0` turns it off. |
| `esphome_advertise` | `true` | Let Home Assistant discover the kiosk. |
| `esphome_node_name` | `waydroid` | Name shown in Home Assistant. Use a different one for each kiosk. |
| `enable_camera` | `true` | Give the app camera permission. |
| `audio_output_device` | `auto` | `auto`, `hdmi` or `respeaker`. |
| `audio_input_device` | `auto` | `auto`, `respeaker` or `default`. |
| `audio_volume` | `80` | Volume from 0 to 100. |

With `auto`, sound goes to the device picked in the add-on page. If none is picked it uses HDMI, and the ReSpeaker for the microphone.

## Problems

**Black screen.** Check that the screen was connected before the start and that Protection mode is off.

**Port already in use.** Another add-on has it. Change `remote_admin_port` or `esphome_api_port`.

**No sound or microphone.** Check which devices the log shows as `Audio output` and `Microphone`.

Each log line starts with the seconds since the add-on started, which helps to see where a slow start gets stuck.
