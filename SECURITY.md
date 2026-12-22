# Security

## Reporting a vulnerability

Please do not put the details in a public issue. Use **Security → Report a vulnerability** on this repository. If that button is missing, open an issue that only says you found something, and you will get a private way to send the rest.

Say which version you run (the settings page and the Device screen show it) and what an attacker has to do. This is a spare-time project: expect an answer within about two weeks.

Fixes go into the latest release only.

## What is protected, and what is not

The points under *Plain HTTP*, *The open setup hotspot* and *At rest* are known and left open on purpose; they are not vulnerabilities. A way around the login code is.

The settings can be changed by **someone who is at the display**: nothing else is needed, and nothing less. That is the whole model.

- **Who can change settings.** Only a browser that entered the code from the display. The code never goes over the network, and it is shown only while someone is logging in. Six wrong codes lock login for 10 minutes, then 20, 40 and so on up to about 21 hours (restarting the device ends the lock, but needs physical access); the display shows a lock notice for the first 2 minutes of it. Codes and tokens come from the hardware random number generator and are compared in constant time. A `POST` from another web site (any `Origin` that is not the device's own address) is refused before anything else, and the session cookie is `HttpOnly; SameSite=Strict`. A request for any other `Host` than the device's own IP is redirected to it first: in the setup hotspot every name resolves to the device, and no page may be shown under a foreign name. The pages run no script and refuse to be shown inside another site (`Content-Security-Policy`, `X-Frame-Options`).
- **Someone on the WiFi can annoy, not get in.** Anyone in the same network can keep the login locked (one request for a code, then 6 wrong guesses, each time a lock ends), so the owner has to restart the device to log in. They can also light up the display for 2 minutes at a time by requesting codes. Sessions that are already open are not affected by the lock.
- **Plain HTTP.** The pages are not encrypted. Anyone who can read your WiFi traffic can see the session cookie and take over the session, and can read the OpenWeatherMap key and the InfluxDB token when the device sends them: the weather request carries the key in its URL and the history push carries the token in a header, both over plain HTTP. The location lookup (ip-api.com, from your public IP address) is plain HTTP too. Use a WiFi network you trust, and a long WPA2/WPA3 passphrase.
- **The open setup hotspot.** `CYD-Air-XXXX` has no password, so anyone nearby can join it while it is open (no WiFi configured, or none reachable for about a minute) and can see the pages and the session cookie. They still cannot log in without reading the display. Whoever reads the display can, so do not leave a device in setup mode where strangers can see it. The WiFi passwords you type there cross the open hotspot unencrypted.
- **At rest.** The settings, including secrets, sit unencrypted in flash (see [Configuration](docs/guide.md#configuration)); someone holding the device can read them.
- **Not covered.** HTTPS, and logins that survive a restart.

The design is in [`docs/design/settings-login.md`](docs/design/settings-login.md).
