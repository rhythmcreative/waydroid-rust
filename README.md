<h1 align="center">waydroid-rust</h1>

<div align="center">

<p><i>Android kiosk for Home Assistant, using Waydroid and Kiosk Satellite.</i></p>

[![Home Assistant](https://img.shields.io/badge/Home%20Assistant-41BDF5?style=for-the-badge&logo=homeassistant&logoColor=white)](https://www.home-assistant.io/)
[![Waydroid](https://img.shields.io/badge/Waydroid-00B0FF?style=for-the-badge&logo=linux&logoColor=white)](https://waydro.id/)
[![Rust](https://img.shields.io/badge/Rust-000000?style=for-the-badge&logo=rust&logoColor=white)](https://www.rust-lang.org/)

</div>

This add-on runs Android on the screen connected to your Home Assistant device and opens [Kiosk Satellite](https://github.com/jxlarrea/kiosk-satellite) on it. Touch, sound, microphone and camera work inside Android.

It is made for the Raspberry Pi 5. There is also an amd64 image.

## Install

1. In Home Assistant go to **Settings > Add-ons > Add-on Store > ⋮ > Repositories**.
2. Add `https://github.com/rhythmcreative/waydroid-rust`
3. Install **Waydroid Rust**.
4. Turn off **Protection mode**. The add-on needs access to the screen and to binder.
5. Connect your screen and press **Start**.
6. Open `http://<device-ip>:2324` to set up the app.

[![Add repository to Home Assistant](https://my.home-assistant.io/badges/supervisor_add_addon_repository.svg)](https://my.home-assistant.io/redirect/supervisor_add_addon_repository/?repository_url=https%3A%2F%2Fgithub.com%2Frhythmcreative%2Fwaydroid-rust)

The first start downloads about 1 GB of Android images, so it takes a while.

## Coming from Kiosk-waydroid

This is a new add-on, not an update. Uninstall the old one first, both use the same screen and ports. Android data is not moved over.

## Options

See the [add-on README](waydroid-rust/README.md).

## How it works

`kioskd` is a small Rust program that starts the [Cage](https://github.com/cage-kiosk/cage) compositor and Waydroid, installs the app, forwards its ports to your network and restarts whatever stops. The code is in [waydroid-rust/kioskd](waydroid-rust/kioskd).

To run the tests:

```sh
cd waydroid-rust/kioskd
cargo test
```
