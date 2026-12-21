# On-device settings

Status: implemented. The page has since got a login, see
[settings-login.md](settings-login.md).

## Why

Until now every setting was compiled in: WiFi and keys from a
build-time secrets file, everything else as constants in
`firmware/src/config.rs`. Changing a WiFi password meant installing the Rust
toolchain, rebuilding and reflashing, and a prebuilt firmware image could
never be shared because it carried someone's credentials.

Goal: anyone can flash one published image and set the dashboard up from a
phone, in any country, without a toolchain.

## Decisions (by the owner)

- Settings live on the device and are changed through a web page the device
  serves.
- The page is **always reachable in the home network** at
  `http://<device IP>/`. No password to remember; changing settings needs
  a code shown on the display ([settings-login.md](settings-login.md)).
- Without configured WiFi (or when the configured networks stay unreachable)
  the device opens its own hotspot for the first setup.

## Design

### What can be set

| Group | Fields | Notes |
|---|---|---|
| WiFi | a list of networks (up to 20, what fits a 4 KiB slot): SSID, password | strongest in range wins |
| Weather | OpenWeatherMap API key | |
| Location | automatic (IP) or fixed: city name, latitude, longitude | |
| Display | language (English/German), time zone, brightness day/night | time zone from a list of common zones, or a custom POSIX rule |
| Room sensor | temperature offset (°C) | |
| Alarm | buzzer on/off, touch click on/off, quiet hours from/to | cooldown stays 5 min |
| History | InfluxDB URL, org, bucket, token | empty token = off |

**Secrets are write-only:** WiFi passwords, the API key and the InfluxDB
token are never sent back to the browser. The form shows "set" / "not set";
an empty field keeps the stored value, a separate checkbox clears it.
Nobody can read the secrets through the page.

### Defaults

`firmware/config.toml` (git-ignored, template `config.example.toml`)
is optional and holds the defaults for a fresh
device, at build time. Without it the defaults are: no WiFi, English,
Central European time, automatic location, offset −9.8 °C, brightness
70/20 %, quiet hours 22–07, buzzer and click on, no InfluxDB.

### Storage

The settings are stored in the `nvs` partition (0x9000, 24 KiB; the firmware
does not use ESP-IDF's NVS). Two 4 KiB slots at 0x9000 and 0xA000 alternate:

```
magic "CYDS" | format u16 | sequence u32 | length u16 | CRC-32 u32 | payload
```

Load picks the valid slot with the higher sequence; save writes the other
slot, so a power cut during a save keeps the previous settings. The payload
is a small tag-length-value list (`tag u8, length u8, bytes`): unknown tags
are skipped and missing tags take the default, so later firmware versions can
add fields without a migration. Nothing valid stored → defaults.

Encoding, decoding and validation live in `core::settings` with host tests.

### Applying

Saving validates, writes to flash and puts the settings into effect right
away, without a restart: tasks read the current values when they use them.
A change of the network list makes the WiFi task reconnect (only if the
current network was removed or changed); a new weather key, location or
language makes the network jobs fetch again.

### Web server

- Plain HTTP/1.0 on port 80, `Connection: close`.
- Several pages instead of one long form: Overview (`/`, a summary of every
  area), WiFi (`/wifi`: list with remove buttons, add form), Weather, Display,
  Sensor & alarm, History. `POST` to a page's path saves only that page's
  fields and redirects back with a "Saved" notice; validation errors re-render
  the page with the message. Any other path redirects to `/` (captive
  portal).
- Server-rendered HTML with inline CSS, no JavaScript needed, readable on a
  phone. The pages follow the browser's language (`Accept-Language`);
  the display language is a separate setting. Rendering and form parsing
  (`application/x-www-form-urlencoded`) live in `core` and are tested on the
  host.
- Two listening sockets per network: browsers open two connections at once.

### Hotspot (first setup and fallback)

- SSID `CYD-Air-XXXX` (last 2 bytes of the MAC), **open**, IP
  192.168.4.1/24, DHCP server (edge-dhcp), DNS that answers every A query
  with 192.168.4.1 so phones show the page by themselves.
- Opened when no network is configured, or when the configured networks
  were unreachable for 1 minute (then station and access point run
  together and the station keeps retrying; the hotspot closes once the
  station is connected; the wait restarts then, `core::hotspot::Fallback`).
  The backoff wait never sleeps past that deadline.
- First start (no network saved): the display shows a setup screen with the
  hotspot name, address, and a QR code that joins the hotspot. Fallback
  (a network is saved): the normal screens stay and the Device screen shows
  the hotspot name, `http://192.168.4.1/` and the join QR code.
- The WiFi page lists the networks in range (`core::nearby`: no hidden or
  control-character names, one entry per name, strongest first, at most 6).
  The page is written with `web::write_page_fitting`: if it does not fit
  the 12 KiB page buffer (19 saved names made of `"` leave room for two rows),
  it is written again with fewer rows, never served cut off. The `connection`
  task owns the radio and scans on request (`SCAN_REQUEST`) at every wait,
  never while connecting; with no network saved it runs access point and an
  unnamed station, because ESP-IDF cannot scan in access-point-only mode.
  The web server asks for a scan before it takes the page buffer: on
  `GET /wifi` when the list is older than 30 s, and on `POST action=scan`
  (*Search again*), waiting up to 6 s. Both need a session.
- The style sheet (`core/src/web.css`) is sent from flash between the two
  halves of the page (`web::split_at_style`), so it takes none of the buffer
  and no second request, which could be refused while both sockets are busy.
- A network added from the list is posted as `action=add` like a typed one.

### Display

- A fourth screen **Device**: address of the settings page with a QR code,
  WiFi network and signal, firmware version. Tap order: Overview → Air →
  Weather → Device.
- A **Setup** screen replaces the normal screens while the hotspot is open
  and no network is saved (first start).

## Not in scope

- mDNS (`cyd-air.local`), HTTPS, flash encryption: settings are stored in
  plain text in flash, like ESP-IDF's NVS by default.
- Firmware updates over the air.
