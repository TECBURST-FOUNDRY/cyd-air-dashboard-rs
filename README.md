<div align="center">

# CYD Air Dashboard

**Indoor air quality, room climate and weather on a $15 touch screen, written in async embedded Rust.**

[![CI](https://github.com/TECBURST-FOUNDRY/cyd-air-dashboard-rs/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/TECBURST-FOUNDRY/cyd-air-dashboard-rs/actions/workflows/ci.yml)
![no_std](https://img.shields.io/badge/no__std-✓-informational)
![Embassy](https://img.shields.io/badge/async-Embassy-blueviolet)
![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)

<img src="docs/images/overview.png" width="300" alt="Overview screen"> <img src="docs/images/air.png" width="300" alt="Air quality screen"> <img src="docs/images/weather.png" width="300" alt="Weather screen">

*Rendered by `ui/examples/preview.rs` with the same drawing code the firmware uses.*

</div>

The dashboard runs on the ESP32 "Cheap Yellow Display" (ESP32-2432S028R) with an ENS160 + AHT21 sensor board. It tells you in plain words whether the air in the room is fresh or stuffy, and when to open a window. It also shows the room temperature and humidity, the weather outside and the forecast for the next hours. The history can go to InfluxDB for Grafana.

It is a rewrite of a C++/Arduino firmware in Rust: `no_std`, async tasks on [Embassy](https://embassy.dev) (`esp-rtos` supplies only the scheduler the WiFi radio needs), and every decision the device makes is unit-tested on the host.

## Contents

- [What the screens tell you](#what-the-screens-tell-you)
- [Hardware](#hardware)
- [Getting started](#getting-started)
- [Setting it up](#setting-it-up)
- [Using it](#using-it)
- [Configuration](#configuration)
- [Security](#security)
- [Architecture](#architecture)
- [Development](#development)
- [Design notes](#design-notes)
- [License](#license)

## What the screens tell you

Tap the screen to move to the next page. The dots at the bottom show where you are.

| Screen | What you see |
|---|---|
| **Overview** | Outside and inside temperature and humidity. Below them, one word for the air in the room, what to do about it, and a good-to-bad scale. |
| **Air quality** | Every reading with its own rating: CO2, gases (TVOC), temperature, humidity. |
| **Weather** | Current weather, feels-like temperature, wind, humidity, the next sunrise or sunset, and a forecast for the next 12 hours in 3-hour steps with the chance of rain. |
| **Device** | The address of the settings page with a QR code, the WiFi network and its signal, the firmware version. |

The air rating is the worse of the CO2 and the gas rating:

| Rating | Advice | CO2 (estimated) | Gases (TVOC) |
|---|---|---|---|
| 🟢 **Fresh air** | Excellent | < 600 ppm | < 65 ppb |
| 🟢 **Good** | All fine | < 1000 ppm | < 220 ppb |
| 🟡 **Getting stuffy** | Ventilate soon | < 1400 ppm | < 660 ppb |
| 🟠 **Stuffy** | Ventilate now! | < 2000 ppm | < 1500 ppb |
| 🔴 **Unhealthy** | Open windows! | ≥ 2000 ppm | ≥ 1500 ppb |

The limits follow the ASHRAE/REHVA CO2 traffic light and the TVOC steps of the German Federal Environment Agency (UBA). The ENS160 **estimates** CO2 from the gases it measures; it is not a true CO2 sensor, and the screen says so.

Humidity is rated *too dry* below 30 %, *ideal* from 40 % to 60 %, and *too humid* above 65 %, where mould becomes a risk. Room temperature is *comfortable* from 20 °C to 24 °C.

**When the air turns stuffy**, the rating and its colour change and the buzzer beeps three times. It beeps again only after the air has clearly improved, at most every 5 minutes, and never between 22:00 and 07:00. Humidity above 65 % raises the same alarm. The buzzer can be switched off on the settings page; the display never switches itself on.

**After power-on** the gas sensor needs about 3 minutes to warm up; the screen counts down instead of showing numbers that would be wrong. A brand-new sensor learns its environment for about an hour.

**The dot in the top right corner** is green when the internet is reachable, orange when WiFi works but the internet does not, and red when there is no WiFi. When there is no weather, the weather screen says why: no WiFi, no API key, key rejected, data too old.

## Hardware

| Part | Notes |
|---|---|
| **ESP32-2432S028R** ("Cheap Yellow Display") | ESP32-WROOM-32, 2.8″ ILI9341 320×240 TFT, XPT2046 resistive touch |
| **ENS160 + AHT21** breakout | eCO2/TVOC and temperature/humidity on one I²C board (e.g. ARCELI) |
| **Passive buzzer** (optional) | e.g. KY-006 |

Wiring to the CYD's extension connectors:

| Sensor board | CYD | | Buzzer | CYD |
|---|---|---|---|---|
| VCC | 3.3 V (CN1) | | Signal | GPIO 26 |
| GND | GND (CN1) | | GND | GND |
| SDA | GPIO 22 (CN1) | | | |
| SCL | GPIO 27 (CN1) | | | |

Both ENS160 addresses (0x52 and 0x53) are found automatically.

**Power:** use a USB power supply with at least 1 A. On a weak USB port, such as some PC ports or hubs, the radio's start-up current can cut the supply, and the board restarts a few times before it comes online.

## Getting started

**1. Install the Xtensa Rust toolchain and the flasher.**

```bash
cargo install espup espflash --locked
```

```bash
espup install
```

`espup` writes `~/export-esp.sh`; load it in every new shell before building:

```bash
. ~/export-esp.sh
```

**2. Optional: preset the settings.** Everything can be set up later from a phone (see [Setting it up](#setting-it-up)). If you would rather build the device ready to go, copy the template and fill in your WiFi network(s), an [OpenWeatherMap API key](https://openweathermap.org/api) (the free plan is enough) and anything else you want to preset:

```bash
cp firmware/config.example.toml firmware/config.toml
```

`config.toml` is git-ignored and only provides the defaults of a freshly flashed device; settings saved on the device win.

**3. Build and flash** with the board connected over USB.

```bash
cd firmware && cargo run --release
```

`cargo run` flashes through `espflash` and opens the serial monitor. On the very first start the radio calibrates itself once and saves the result; this takes a moment longer.

## Setting it up

All settings live on the device and are changed in a web browser. No app, no account, no toolchain.

**First start.** Without a WiFi network the device opens its own hotspot **`CYD-Air-XXXX`** and shows a setup screen:

1. Scan the QR code with your phone, or join the hotspot by hand.
2. The settings page usually opens by itself; otherwise open `http://192.168.4.1/`.
3. **Log in** (see below): the page asks for a code that the device shows on its display.
4. Pick your network from *Networks nearby* on the *WiFi* page (an open network with one button, a protected one after typing its password), or type its name by hand for a hidden one. The device joins your network right away; the other pages hold the weather key, display, alarm and history settings.

**Later.** The **Device** screen shows the page's address in your network, e.g. `http://192.168.1.52/`, with a QR code. Anyone in your WiFi can open it, but changing settings needs a login.

**Logging in.** There is no password to remember; the display is the proof that you are at the device, like pairing a Bluetooth device:

1. Open the settings page. Without a session it shows the login page with one button, *Show code on the device*.
2. The device draws a 6-digit code over whatever screen is up and switches the backlight on, even if it was off. The code, a note that someone is logging in and the time left are the whole screen; a tap does not dismiss it.
3. Type the code into the page. The browser gets a session and shows the settings; the display goes back to what it showed, and the backlight to the state it was in.

A code is valid for 2 minutes; asking again while it is shown keeps the same code. After 6 wrong codes (counted over all browsers) login is locked for 10 minutes, and each further lock lasts twice as long (up to about 21 hours) until someone logs in; unplugging and plugging in the device ends the lock at once. When the lock starts, the display shows a notice ("Settings login locked", minutes left, restart) for 2 minutes, so whoever is at the device sees it; after that it stays dark until the lock ends. A session ends after 30 minutes without a request, on *Log out* or on restart; two sessions can be open at a time, a third login ends the oldest.

The overview shows the room air and leads to the pages WiFi, Weather, Display, Sensor & alarm and History, in your browser's language and its light or dark theme. On a phone it works like an app: the overview is the menu, every page has a way back on top. A wide window gets a sidebar and panes. It is plain HTML and CSS served by the device, without JavaScript.

<img src="docs/images/web-phone-home.png" width="200" alt="Settings overview on a phone"> <img src="docs/images/web-phone-wifi.png" width="200" alt="WiFi page on a phone"> <img src="docs/images/web-desktop.png" width="430" alt="Settings overview in a desktop window">

*Sample data, written by `core/examples/web_preview.rs`.*

Changes take effect immediately, without a restart. Passwords and keys are write-only, even when logged in. The page shows whether one is set, never the value: leave the field empty to keep it, switch on *Delete the stored value* to remove it. Pointing the InfluxDB URL at another host or port needs the token entered again, so a stored token is never sent to a server it was not typed for.

If none of your networks can be reached for about a minute, for example after moving or a new router, the hotspot opens again until the device is back online. The normal screens stay; the **Device** screen then shows the hotspot name, a QR code to join it and `192.168.4.1`. Join it, log in and choose the new network from the list. The list comes from a scan (opening the page scans when it is older than 30 s; *Search again* scans anew). Enterprise, WEP and other networks the device cannot join are listed but cannot be added. Some hotel and airport networks ask for a login on a web page; the device cannot do that, so it joins without internet (air quality works, time and weather do not), and a phone on such a network may not be able to reach the settings page.

## Using it

| Action | Result |
|---|---|
| **Tap** | next screen (or wake the display) |
| **Hold for 2 seconds** | display off / on; sensors, alarm and history keep running |
| **Open the settings page** | login code on the display for 2 minutes (or the lock notice, see above); touch is ignored meanwhile |

The backlight dims to 20 % during the quiet hours. Only a touch switches the display back on. The one exception is the login screen, the code or the lock notice: it lights the display for its 2 minutes (at least 20 %, by day and at night) and then restores the previous state; a press that began during it does nothing afterwards. Alarms never switch the display on.

Over the USB serial port (115200 baud), **`n`** shows the next screen and **`s`** sends a screenshot. `tools/screenshot.py` saves it as PNG (needs `pyserial`). Any `s` byte on that port starts the transfer, which takes about 13 s and stops every task meanwhile (display, sensors, WiFi); the port is a debugging aid, not an interface for a deployed device:

```bash
python3 tools/screenshot.py overview.png air.png weather.png
```

## Configuration

| Setting | Default | |
|---|---|---|
| WiFi | none | a list of networks (up to 20); the strongest in range is used |
| OpenWeatherMap key | none | needed for the weather screen |
| Location | automatic | from your IP address, or a fixed city with latitude and longitude |
| Language | English | English or German |
| Time zone | Central Europe | a list of common zones, or any POSIX TZ rule |
| Brightness day / night | 70 % / 20 % | night = the quiet hours |
| Temperature offset | −9.8 °C | the sensor sits next to warm electronics; calibrate against a thermometer: *actual − shown* |
| Buzzer, touch click | on | |
| Quiet hours | 22–07 | no beeps; the backlight dims |
| InfluxDB | off | URL, organisation, bucket and token for the history |

**How the settings are stored.** They live in two alternating 4 KiB slots in the `nvs` flash partition, each with a sequence number and a CRC-32. A power cut while saving keeps the previous settings. The format is tag-length-value, so newer firmware reads older settings and fills in defaults for anything new. Like ESP-IDF's NVS, the flash is not encrypted: someone holding the device can read it.

Fixed timings, such as sensor and weather intervals, are in [`firmware/src/config.rs`](firmware/src/config.rs).

## Security

The settings can be changed by **someone who is at the display**: nothing else is needed, and nothing less. That is the whole model.

- **Who can change settings.** Only a browser that entered the code from the display. The code never goes over the network, and it is shown only while someone is logging in. Six wrong codes lock login for 10 minutes, then 20, 40 and so on up to about 21 hours (restarting the device ends the lock, but needs physical access); the display shows a lock notice for the first 2 minutes of it. Codes and tokens come from the hardware random number generator and are compared in constant time. A `POST` from another web site (any `Origin` that is not the device's own address) is refused before anything else, and the session cookie is `HttpOnly; SameSite=Strict`. A request for any other `Host` than the device's own IP is redirected to it first: in the setup hotspot every name resolves to the device, and no page may be shown under a foreign name. The pages run no script and refuse to be shown inside another site (`Content-Security-Policy`, `X-Frame-Options`).
- **Someone on the WiFi can annoy, not get in.** Anyone in the same network can keep the login locked (one request for a code, then 6 wrong guesses, each time a lock ends), so the owner has to restart the device to log in. They can also light up the display for 2 minutes at a time by requesting codes. Sessions that are already open are not affected by the lock.
- **Plain HTTP.** The pages are not encrypted. Anyone who can read your WiFi traffic can see the session cookie and take over the session, and can read the OpenWeatherMap key and the InfluxDB token when the device sends them: the weather request carries the key in its URL and the history push carries the token in a header, both over plain HTTP. The location lookup (ip-api.com, from your public IP address) is plain HTTP too. Use a WiFi network you trust, and a long WPA2/WPA3 passphrase.
- **The open setup hotspot.** `CYD-Air-XXXX` has no password, so anyone nearby can join it while it is open (no WiFi configured, or none reachable for about a minute) and can see the pages and the session cookie. They still cannot log in without reading the display. Whoever reads the display can, so do not leave a device in setup mode where strangers can see it. The WiFi passwords you type there cross the open hotspot unencrypted.
- **At rest.** The settings, including secrets, sit unencrypted in flash (see [Configuration](#configuration)); someone holding the device can read them.
- **Not covered.** HTTPS, and logins that survive a restart.

The design is in [`docs/design/settings-login.md`](docs/design/settings-login.md).

## Architecture

The workspace is split by what each part may depend on. Everything except `firmware` builds and tests on the host.

```mermaid
flowchart LR
    core["<b>core</b><br/>ratings · alarm · time zones<br/>JSON parsers · HTTP · SNTP · DNS<br/>settings · settings page · texts"]
    drivers["<b>drivers</b><br/>ILI9341 · XPT2046<br/>ENS160 · AHT21<br/><i>embedded-hal 1.0</i>"]
    ui["<b>ui</b><br/>screens · fonts · QR codes · gestures<br/><i>embedded-graphics</i>"]
    firmware["<b>firmware</b><br/>Embassy tasks on esp-hal<br/>WiFi · PWM · flash"]
    core --> ui
    core --> firmware
    drivers --> firmware
    ui --> firmware
```

| Crate | Role | Tests |
|---|---|---|
| [`core`](core) | All decisions without hardware: air, humidity and temperature ratings, the alarm state machine with hysteresis, cooldown and quiet hours, POSIX time zones, OpenWeatherMap and ip-api parsers, HTTP/1.0, SNTP, InfluxDB line protocol, the settings format and validation, the settings page and its form parsing, the settings login (code, lock, sessions), captive-portal DNS, every string in English and German. `no_std`, no allocator, no `unsafe`. | 259 unit tests + doc test |
| [`drivers`](drivers) | Device drivers on `embedded-hal` 1.0 traits, with bounded waits instead of endless busy loops. | bus traffic checked with `embedded-hal-mock` |
| [`ui`](ui) | Draws a plain `View` struct onto any `embedded-graphics` target: the panel on the device, an image on the host. | render tests and PNG previews |
| [`firmware`](firmware) | The glue: one Embassy task per device, sharing small values. | built in CI for `xtensa-esp32-none-elf` |

The firmware runs these tasks on one core:

| Task | Does |
|---|---|
| `sensors` | reads both sensors every 10 s (5 s while warming up), corrects them and decides on alarms |
| `display` | builds a `View` once a second, renders only what changed, polls touch every 20 ms, sets the backlight, shows the login code |
| `buzzer` | plays clicks and alarms |
| `wifi` | joins the strongest configured network, reconnects with backoff, opens the setup hotspot when needed |
| `online` | clock (SNTP, hourly), location, weather (every 5 min), InfluxDB push (every 30 s) |
| `web` | the settings pages and the login, two listeners each in the home network and the hotspot |
| `captive` | DHCP and DNS for the setup hotspot |

## Development

Host tests for the three portable crates:

```bash
for c in core drivers ui; do (cd $c && cargo test); done
```

See every screen without hardware. This renders all screens in both languages, plus the warm-up, offline and stuffy-air states, into PNG files:

```bash
cd ui && cargo run --example preview -- /tmp/preview
```

The settings pages, as HTML files to open in a browser:

```bash
cd core && cargo run --example web_preview -- /tmp/web-preview
```

CI runs on every pull request:
- `rustfmt` and `clippy -D warnings` on all crates;
- the host tests;
- the firmware build for the ESP32;
- `actionlint` and `zizmor` on the workflows.

The repository follows a `dev` → `main` flow: features merge into `dev`, releases are fast-forwarded to `main`.

## Design notes

**Redraw only what changed.** Each screen region hashes the content it shows (FNV-1a). A region is cleared and redrawn only when its hash changes, so the screen never flickers and an unchanged second costs no SPI traffic at all. A render test checks that unchanged data draws zero pixels.

**Anti-aliased text without a frame buffer.** The Noto Sans glyphs are rasterised at build time with 8-bit coverage. Each glyph is blended against the known background colour and sent to the panel in one window write, instead of one write per pixel. A 320×240 frame buffer would need 150 KB of the ESP32's RAM.

**Readings you can trust.**
- The AHT21 sits next to the warm gas sensor heater. The firmware removes that self-heating and converts the humidity to room temperature as well, since the same air is warmer at the sensor.
- The ENS160 is compensated with the conditions at the sensor itself.
- Gas values that stop updating are marked invalid instead of showing the last numbers forever.

**The boot loop that wasn't a bug in the code.** With WiFi enabled, the board restarted every second on USB power. The radio's full RF calibration on every start drew enough current to cut the supply. ESP-IDF avoids this by storing the calibration, and the firmware now does the same:
- the radio starts before the backlight and the gas heater;
- the CPU runs at 80 MHz;
- the calibration data is saved to the `phy_init` flash partition with a CRC, so later starts only calibrate partially.

**Black on a TN panel.** The CYD's panel cannot show true black: some light always passes. The backlight is dimmed with PWM, which makes black look darker, and dims further at night.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.

The bundled Noto Sans fonts are under the [SIL Open Font License](assets/fonts/OFL.txt).
