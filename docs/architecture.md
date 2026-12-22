# Architecture and development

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
| [`core`](../core) | All decisions without hardware: air, humidity and temperature ratings, the alarm state machine with hysteresis, cooldown and quiet hours, POSIX time zones, OpenWeatherMap and ip-api parsers, HTTP/1.0, SNTP, InfluxDB line protocol, the settings format and validation, the settings page and its form parsing, the settings login (code, lock, sessions), captive-portal DNS, every string in English and German. `no_std`, no allocator, no `unsafe`. | 259 unit tests + doc test |
| [`drivers`](../drivers) | Device drivers on `embedded-hal` 1.0 traits, with bounded waits instead of endless busy loops. | bus traffic checked with `embedded-hal-mock` |
| [`ui`](../ui) | Draws a plain `View` struct onto any `embedded-graphics` target: the panel on the device, an image on the host. | render tests and PNG previews |
| [`firmware`](../firmware) | The glue: one Embassy task per device, sharing small values. | built in CI for `xtensa-esp32-none-elf` |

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
