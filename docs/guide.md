# User guide

How to read the screens, set the device up and change its settings. Building and flashing: [README](../README.md#quick-start).

## The screens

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

Fixed timings, such as sensor and weather intervals, are in [`firmware/src/config.rs`](../firmware/src/config.rs).

**Preset at build time (optional).** To flash a device that is ready to go, copy the template and fill in your WiFi networks, the weather key and anything else:

```sh
cp firmware/config.example.toml firmware/config.toml
```

The file is git-ignored and only provides the defaults of a freshly flashed device; settings saved on the device win. A firmware image built with it contains these values, so do not share that image.

## If something does not work

- **The board restarts a few times before it comes online.** The radio's start-up current cuts the supply on a weak USB port, such as some PC ports or hubs. Use a power supply with at least 1 A.
- **The very first start takes longer.** The radio calibrates itself once and saves the result.
- **Sensor address.** Both ENS160 addresses (0x52 and 0x53) are found automatically.
