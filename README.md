<div align="center">

# CYD Air Dashboard

[![CI](https://github.com/TECBURST-FOUNDRY/cyd-air-dashboard-rs/actions/workflows/ci.yml/badge.svg?branch=dev)](https://github.com/TECBURST-FOUNDRY/cyd-air-dashboard-rs/actions/workflows/ci.yml?query=branch%3Adev)
[![License: AGPL-3.0](https://img.shields.io/badge/license-AGPL--3.0-blue)](LICENSE)
![Rust, no_std](https://img.shields.io/badge/Rust-no__std-b7410e?logo=rust&logoColor=white)
![ESP32](https://img.shields.io/badge/ESP32-Cheap_Yellow_Display-e7352c?logo=espressif&logoColor=white)

<img src="docs/images/overview.png" width="270" alt="Overview screen"> <img src="docs/images/air.png" width="270" alt="Air quality screen"> <img src="docs/images/weather.png" width="270" alt="Weather screen">

</div>

**Know when to open the window.** This firmware turns a $15 ESP32 touch display and a small sensor board into an air quality monitor that says in plain words whether the air is fresh or stuffy, with the weather outside next to it.

## Features

- Air rating from CO2 (estimated) and gases, with advice on when to ventilate
- Room temperature and humidity, weather and a 12-hour forecast
- Quiet by design: optional beep on bad air, never at night, and an alarm never switches the display on
- Set up from the phone: WiFi from a list, no app, no account
- Settings protected by a code that only the display shows
- English and German
- Optional history in InfluxDB, for Grafana

<img src="docs/images/web-phone-home.png" width="170" alt="Settings on a phone"> <img src="docs/images/web-phone-wifi.png" width="170" alt="WiFi page on a phone"> <img src="docs/images/web-desktop.png" width="470" alt="Settings in a desktop window">

*All pictures show sample data.*

## Hardware

- **ESP32-2432S028R**, the "Cheap Yellow Display"
- **ENS160 + AHT21** sensor board
- Passive buzzer (optional), e.g. KY-006
- USB power supply with at least 1 A

| Sensor board | CYD connector CN1 | | Buzzer | CYD |
|---|---|---|---|---|
| VCC | 3.3 V | | Signal | GPIO 26 |
| GND | GND | | GND | GND |
| SDA | GPIO 22 | | | |
| SCL | GPIO 27 | | | |

## Quick start

```sh
cargo install espup espflash --locked
espup install && . ~/export-esp.sh

cd firmware && cargo run --release    # builds, flashes over USB, opens the log
```

Then scan the QR code on the display with your phone, enter the code it shows, and pick your WiFi. The weather needs a free [OpenWeatherMap key](https://openweathermap.org/api).

Tap for the next screen, hold for 2 seconds to switch the display off.

## Security

The settings page is plain HTTP: use it in a network you trust. What is protected and what is not: [SECURITY.md](SECURITY.md).

## More

- [User guide](docs/guide.md): ratings, setup, all settings
- [Architecture and development](docs/architecture.md): crates, tests, design notes

## License

[GNU AGPL-3.0](LICENSE) (`AGPL-3.0-only`). Copyright (C) 2026 TECBURST and contributors.

If you distribute a modified version, or let others use one over a network, you must offer them its source code.

As an additional permission under section 7 of the license, you may combine this program with Espressif's binary WiFi and PHY libraries for the ESP32 and distribute the result; their source code is not part of what you must offer.

The Noto Sans fonts are under the [SIL Open Font License](assets/fonts/OFL.txt). Versions up to 0.2.0 were released under MIT or Apache-2.0.
