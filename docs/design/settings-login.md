# Settings login: a code on the display

## Why

The settings page used to be open to anyone in the WiFi (see
[on-device-settings.md](on-device-settings.md)). Anyone there could change
every setting, and a web page open in any browser on the network could do the
same with a hidden form. Pointing the InfluxDB URL at another host while
leaving the token field empty sent the stored token to that host.

Goal: only someone standing at the device can change its settings, without a
password to remember.

## How it works

Like pairing a Bluetooth device:

1. The browser opens any settings page. Without a valid session it gets the
   login page instead, with one button: **Show code on the device**.
2. The device draws a random 6-digit code on its display, over whatever screen
   is up. The page now asks for the code.
3. The right code starts a session: the browser gets a cookie and sees the
   settings. The code disappears from the display.

The display is the proof of presence: the code is never sent over the
network, and it is shown only while someone is logging in.

### Rules

| Rule | Value |
|---|---|
| Code | 6 digits, uniform from the hardware RNG (true random while the radio is on) |
| A code is valid for | 2 minutes, or until the right code is entered |
| Asking again while a code is shown | keeps the same code and its expiry |
| Wrong codes before the lock | 6, counted across all browsers; a new code does not reset the count |
| Lock | 10 minutes, doubled with every further lock up to 1280 minutes: no codes, no logins. A restart (unplug and plug in) ends it at once |
| The doubling resets | on a successful login, on restart |
| Count resets | on a successful login, when the lock ends, on restart |
| Session | 128-bit random token in a cookie, ends after 30 minutes without a request, on restart, or on *Log out* |
| Sessions at a time | 2; a third login ends the oldest |

Six guesses per lock against a million codes: because the lock doubles up to
1280 minutes, someone guessing around the clock gets in with about 0.2 % a
year. With a constant 10 minutes it would be about 27 %. Asking for a code lights up the display, so does the start of a lock;
the 6th wrong code does not leave a dark display behind (see below). Waiting
out the lock needs no access to the device, but restarting to skip it does.

Someone in the same network can keep the login locked: one request for a code
and 6 wrong guesses each time a lock ends. The owner then has to restart the
device to log in. They can also light the display for 2 minutes at a time by
requesting codes. Open sessions are not affected by either.

### Display

While a code is valid the display shows a full login screen: the code in large
digits (`123 456`), a line saying that someone is logging in to the settings,
and the time left. The backlight comes on for those 2 minutes even when it
was switched off, because the person logging in triggered it and needs to
read the code; afterwards it returns to its previous state. A tap does not
dismiss the screen, and a press that began while the screen was up does
nothing after it ends either (it is ignored until released). The backlight is
at least 20 % while the screen is up, by day and at night. Alarms still never
switch the display on.

**Lock notice.** When the 6th wrong code starts the lock, the display shows a
notice instead of the code, for the first 2 minutes of the lock, with the same
rules (backlight on, touch ignored): "Settings login locked. Too many wrong
codes. Unlocks in 10 min. Or restart the device." (German: "Anmeldung
gesperrt. ..."). Without it the code would just vanish and a scripted attack
would flash the display for a moment. For the other 8 minutes the display is
left alone, so requests that only ask for codes cannot light it up.

### Requests

- Every settings page, `GET` and `POST`, needs a valid session. Without one,
  `GET` serves the login page (with status 200, so phones in the hotspot show
  it as the captive portal) and `POST` answers `403`.
- `GET /login`: the login page. `POST /login` with `request=1` asks for a
  code; with `code=<digits>` it logs in. Spaces in the entered code are
  ignored. `POST /logout` ends the session.
- Session cookie: `cyd_session=<32 hex digits>; Path=/; HttpOnly;
  SameSite=Strict`. No `Secure`: the page is plain HTTP.
- A request whose `Host` header is present and is not the device's own IP
  (an explicit `:80` and any letter case are fine) is answered with a `302` to
  the device's address before anything else, also before the `Origin` check.
  In the setup hotspot every DNS name resolves to the device, so
  `http://neverssl.com/` would otherwise show the login page under that name
  and fail with a bare `403` on `POST`; it also stops DNS-rebinding reads.
  With no address yet (no IP) requests are served as they are.
- Only the first `Cookie` header that carries `cyd_session` counts; a later
  one cannot replace it.
- A `POST` whose `Origin` header is present and is not the device's own
  address (`http://<IP>`) is refused with `403`, before anything else. This
  stops forms on other sites even before the login is checked.
- The login page tells the browser what happened: code shown on the device,
  wrong code (attempts left), code expired, locked (minutes left, or restart
  the device).
- Comparing codes and tokens takes the same time whatever matches.

### Settings input

- Every text field rejects control characters (below 0x20 and 0x7F) after
  percent-decoding. `Settings::validate` checks the same for every text field
  (SSIDs, passwords, keys, token, city, URL, org, bucket, time zone), and
  loading from flash treats such a value like any other invalid stored value:
  it takes its default (empty). A WiFi network with such an SSID or password
  is dropped from the loaded list, the others stay. Older firmware could have
  saved such values; this keeps them from reaching a request line.
- The OpenWeatherMap key is percent-encoded in the weather request, like org
  and bucket.
- Changing the InfluxDB URL to another host without entering a token is
  refused ("enter the token for the new server"), so a stored token never
  goes to a host it was not entered for. An empty stored token (history off)
  needs nothing.
- Org and bucket are percent-encoded in the write request.

## Where the code lives

- `core::auth`: the state machine (codes, attempts, lock, sessions) with time
  and randomness passed in, and its tests.
- `core::http`: the `Cookie`, `Origin` and `Host` headers; `Set-Cookie` on
  responses.
- `core::web`, `core::form`: the login page in English and German, the
  log-out button, the input rules above.
- `ui`: the login screen.
- `firmware`: the shared auth state, the RNG, and wiring it into the web
  server and the display.

## Not in scope

- HTTPS. Someone who can read the WiFi traffic can still read a session
  cookie; `SECURITY.md` says so.
- Logins that survive a restart.
