//! Everything that needs the network: clock, location, weather and the
//! InfluxDB history, each on its own schedule.

use crate::{
    clock, config,
    net::{self, NetError},
    settings,
    state::{READINGS, Shared},
    wifi,
};
use core::fmt::Write as _;
use cyd_core::{
    http,
    influx::{self, IndoorSample, OutdoorSample},
    location,
    settings::Location,
    text::Lang,
    time::Backoff,
    weather::{self, CurrentWeather, FORECAST_SLOTS, ForecastSlot},
};
use embassy_net::Stack;
use embassy_time::{Duration, Instant, Timer};
use heapless::String;
use log::{info, warn};

/// Internet reachability as seen by the last request (`None` before any).
pub static INTERNET: Shared<Option<bool>> = Shared::new(None);

/// Last weather and how the latest attempt went.
#[derive(Clone, Debug, Default)]
pub struct WeatherState {
    /// Last good current weather with its fetch time (Unix seconds, if the
    /// clock was set) and monotonic fetch instant.
    pub current: Option<(CurrentWeather, Option<i64>, Instant)>,
    /// Last good forecast.
    pub forecast: Option<[ForecastSlot; FORECAST_SLOTS]>,
    /// The latest attempt was rejected for the API key.
    pub bad_key: bool,
    /// The latest attempt failed for another reason.
    pub failed: bool,
    /// Place name for the weather screen.
    pub city: String<32>,
}

/// Shared with the display.
pub static WEATHER: Shared<WeatherState> = Shared::new(WeatherState {
    current: None,
    forecast: None,
    bad_key: false,
    failed: false,
    city: String::new(),
});

/// When each job runs next.
struct Due {
    time: Instant,
    location: Instant,
    weather: Instant,
    influx: Instant,
}

/// Runs the network jobs forever.
#[embassy_executor::task]
pub async fn run(stack: Stack<'static>) {
    let now = Instant::now();
    let mut due = Due {
        time: now,
        location: now,
        weather: now,
        influx: now + config::INFLUX_INTERVAL,
    };
    let mut place = configured_place();
    let mut influx_backoff = Backoff::new(config::INFLUX_INTERVAL.as_millis(), 5 * 60 * 1000);
    let mut was_up = false;

    loop {
        if settings::ONLINE_CHANGED.signaled() {
            // New key, location or language: fetch again now.
            settings::ONLINE_CHANGED.reset();
            place = configured_place();
            let now = Instant::now();
            due.location = now;
            due.weather = now;
            WEATHER.update(|w| {
                w.bad_key = false;
                w.failed = false;
            });
        }
        let up = wifi::LINK.get() && stack.is_config_up();
        // Every round, not only on the way up: a drop and reconnect during a
        // fetch goes unseen here, but the WiFi task has cleared the address.
        if up && let Some(c) = stack.config_v4() {
            let ip = Some(c.address.address().octets());
            if wifi::ADDRESS.get() != ip {
                info!("Network: address {}", c.address);
                wifi::ADDRESS.set(ip);
            }
        }
        if up && !was_up {
            // Back online: refresh right away instead of waiting for the schedule.
            let now = Instant::now();
            due.weather = now;
            if clock::unix_now().is_none() {
                due.time = now;
            }
        }
        if !up && was_up {
            INTERNET.set(None);
        }
        was_up = up;
        if !up {
            Timer::after(Duration::from_secs(1)).await;
            continue;
        }

        if Instant::now() >= due.time {
            due.time = Instant::now() + sync_time(stack).await;
        }
        if place.is_none() && Instant::now() >= due.location {
            place = locate(stack).await;
            due.location = Instant::now() + config::LOCATION_RETRY;
        }
        if let Some((lat, lon)) = place
            && Instant::now() >= due.weather
        {
            due.weather = Instant::now() + update_weather(stack, lat, lon).await;
        }
        if Instant::now() >= due.influx
            && let Some(server) = settings::influx_endpoint()
        {
            let wait = match push_history(stack, &server).await {
                Ok(()) => {
                    influx_backoff.reset();
                    config::INFLUX_INTERVAL
                }
                Err(e) => {
                    let wait = Duration::from_millis(influx_backoff.next());
                    warn!("InfluxDB: {e:?}, next try in {} s", wait.as_secs());
                    wait
                }
            };
            due.influx = Instant::now() + wait;
        }
        Timer::after(Duration::from_secs(1)).await;
    }
}

fn reached(ok: bool) {
    INTERNET.set(Some(ok));
}

/// Returns the wait until the next sync.
async fn sync_time(stack: Stack<'static>) -> Duration {
    match net::sntp_time(stack, config::NTP_SERVER).await {
        Ok(unix) => {
            reached(true);
            let first = clock::unix_now().is_none();
            clock::set(unix);
            if first && let Some(t) = clock::local_now() {
                info!(
                    "Clock: {:04}-{:02}-{:02} {:02}:{:02}",
                    t.year, t.month, t.day, t.hour, t.minute
                );
            }
            config::TIME_SYNC
        }
        Err(e) => {
            reached(false);
            warn!("Clock: sync failed ({e:?})");
            config::TIME_RETRY
        }
    }
}

async fn locate(stack: Stack<'static>) -> Option<(f32, f32)> {
    let mut buf = [0u8; 1024];
    let path = "/json/?fields=status,message,country,countryCode,city,lat,lon";
    let result = match net::get(stack, "ip-api.com", 80, path, &mut buf).await {
        Ok((200, body)) => location::parse_ip_api(body).map_err(|e| {
            warn!("Location: {e:?}");
        }),
        Ok((status, _)) => {
            warn!("Location: HTTP {status}");
            Err(())
        }
        Err(e) => {
            warn!("Location: {e:?}");
            Err(())
        }
    };
    reached(result.is_ok());
    let loc = result.ok()?;
    info!("Location: {} ({})", loc.city, loc.country_code);
    set_city(&loc.city);
    Some((loc.latitude, loc.longitude))
}

fn set_city(city: &str) {
    WEATHER.update(|w| {
        w.city.clear();
        for ch in city.chars() {
            if w.city.push(ch).is_err() {
                break;
            }
        }
    });
}

/// Fetches current weather and forecast; returns the wait until the next
/// update.
async fn update_weather(stack: Stack<'static>, lat: f32, lon: f32) -> Duration {
    if settings::with(|s| s.owm_key.is_empty()) {
        return config::WEATHER_INTERVAL;
    }
    let lang = match settings::with(|s| s.lang) {
        Lang::De => "de",
        Lang::En => "en",
    };
    let mut buf = [0u8; 6144];

    let current = match owm(stack, "weather", lat, lon, lang, "", &mut buf).await {
        Ok(body) => weather::parse_current(body).map_err(|e| {
            warn!("Weather: {e}");
            Fetch::Failed
        }),
        Err(e) => Err(e),
    };
    let current = match current {
        Ok(c) => c,
        Err(e) => {
            WEATHER.update(|w| {
                w.bad_key = e == Fetch::BadKey;
                w.failed = e == Fetch::Failed;
            });
            return config::WEATHER_RETRY;
        }
    };
    info!("Weather: {:.1} °C, {}", current.temp, current.description);
    let unix = clock::unix_now();
    WEATHER.update(|w| {
        w.current = Some((current, unix, Instant::now()));
        w.bad_key = false;
        w.failed = false;
    });

    // The forecast is extra: without it the screen says it is loading.
    match owm(stack, "forecast", lat, lon, lang, "&cnt=6", &mut buf).await {
        Ok(body) => match weather::parse_forecast(body, unix) {
            Ok(f) => WEATHER.update(|w| w.forecast = Some(f)),
            Err(e) => warn!("Forecast: {e}"),
        },
        Err(_) => warn!("Forecast: request failed"),
    }
    config::WEATHER_INTERVAL
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fetch {
    BadKey,
    Failed,
}

/// One OpenWeatherMap call; never logs the URL, it holds the key.
async fn owm<'b>(
    stack: Stack<'static>,
    endpoint: &str,
    lat: f32,
    lon: f32,
    lang: &str,
    extra: &str,
    buf: &'b mut [u8],
) -> Result<&'b [u8], Fetch> {
    let mut path: String<256> = String::new();
    settings::with(|s| {
        write!(
            path,
            "/data/2.5/{endpoint}?lat={lat:.4}&lon={lon:.4}&units=metric&lang={lang}{extra}&appid="
        )?;
        http::write_query_value(&mut path, &s.owm_key)
    })
    .map_err(|_| Fetch::Failed)?;
    match net::get(stack, "api.openweathermap.org", 80, &path, buf).await {
        Ok((200, body)) => {
            reached(true);
            Ok(body)
        }
        Ok((401, _)) => {
            reached(true);
            warn!("Weather: the API key was rejected (HTTP 401)");
            Err(Fetch::BadKey)
        }
        Ok((status, _)) => {
            reached(true);
            warn!("Weather: HTTP {status}");
            Err(Fetch::Failed)
        }
        Err(e) => {
            reached(false);
            warn!("Weather: {e:?}");
            Err(Fetch::Failed)
        }
    }
}

/// Writes the latest values to InfluxDB.
async fn push_history(
    stack: Stack<'static>,
    server: &settings::InfluxServer,
) -> Result<(), NetError> {
    let r = READINGS.get();
    let indoor = IndoorSample {
        climate_valid: r.climate.is_some(),
        temperature: r.climate.map_or(0.0, |c| c.temperature),
        humidity: r.climate.map_or(0.0, |c| c.humidity),
        air_valid: r.air.state.usable(),
        eco2: r.air.eco2,
        tvoc: r.air.tvoc,
        air_index: cyd_core::air::rate_air(r.air.eco2, r.air.tvoc).index(),
    };
    let outdoor = match WEATHER.get().current {
        Some((c, _, at)) if at.elapsed() < config::WEATHER_STALE => OutdoorSample {
            valid: true,
            temperature: c.temp,
            humidity: c.humidity,
            wind_speed: c.wind_speed,
            pressure: c.pressure,
        },
        _ => OutdoorSample::default(),
    };
    let Ok(body) = influx::build_line_protocol::<256>(&indoor, &outdoor) else {
        return Err(NetError::RequestTooLong);
    };
    if body.is_empty() {
        return Ok(());
    }
    // Org and bucket are typed by the user: encode them, so they cannot
    // add a parameter or a header line.
    let mut path: String<256> = String::new();
    let mut auth: String<160> = String::new();
    let _ = path.push_str("/api/v2/write?org=");
    http::write_query_value(&mut path, &server.org).map_err(|_| NetError::RequestTooLong)?;
    let _ = path.push_str("&bucket=");
    http::write_query_value(&mut path, &server.bucket).map_err(|_| NetError::RequestTooLong)?;
    path.push_str("&precision=s")
        .map_err(|_| NetError::RequestTooLong)?;
    write!(auth, "Token {}", server.token).map_err(|_| NetError::RequestTooLong)?;
    match net::post(
        stack,
        &server.host,
        server.port,
        &path,
        &auth,
        body.as_bytes(),
    )
    .await?
    {
        204 => Ok(()),
        status => {
            warn!("InfluxDB: HTTP {status}");
            Err(NetError::Protocol)
        }
    }
}

/// The fixed location from the settings (and its city on screen), or `None`
/// to find it from the IP address.
fn configured_place() -> Option<(f32, f32)> {
    let fixed = settings::with(|s| match &s.location {
        Location::Fixed {
            city,
            latitude,
            longitude,
        } => Some((city.clone(), *latitude, *longitude)),
        Location::Auto => None,
    });
    fixed.map(|(city, lat, lon)| {
        set_city(&city);
        (lat, lon)
    })
}
