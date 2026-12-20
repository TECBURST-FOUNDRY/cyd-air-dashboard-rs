//! WiFi: the station joins the strongest configured network; the setup
//! hotspot opens when there is none, or while the configured networks stay
//! unreachable.

use crate::{phy_cal, settings, state::Shared};
use core::fmt::Write as _;
use cyd_core::{
    hotspot::Fallback,
    nearby::{self, Kind, MAX_NEARBY, Nearby},
    settings::Network,
    time::Backoff,
};
use embassy_futures::select::{Either3, Either4, select3, select4};
use embassy_net::Runner;
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, signal::Signal};
use embassy_time::{Duration, Instant, Timer};
use esp_hal::peripherals::WIFI;
use esp_radio::wifi::{
    AuthenticationMethod, AuthenticationMethodConfig, Config, ControllerConfig, Interface,
    WifiController, ap::AccessPointConfig, scan::ScanConfig, sta::StationConfig,
};
use heapless::{String, Vec};
use log::{info, warn};

/// 11 dBm on the 0.25 dBm scale. Full power browns out the CYD's regulator
/// on USB power and reboots the board.
const TX_POWER: i8 = 44;
/// The hotspot opens after the configured networks were unreachable this long.
const FALLBACK_AFTER_MS: u64 = 60_000;
/// Access points a scan returns at most (the list keeps the strongest few).
const SCAN_MAX: usize = 40;
/// Address of the device in its own hotspot.
pub const HOTSPOT_IP: [u8; 4] = [192, 168, 4, 1];

/// The station is associated with a network (says nothing about the internet).
pub static LINK: Shared<bool> = Shared::new(false);
/// Network name and signal strength (dBm) while associated.
pub static SIGNAL: Shared<Option<(String<32>, i8)>> = Shared::new(None);
/// The station's IPv4 address once DHCP is done.
pub static ADDRESS: Shared<Option<[u8; 4]>> = Shared::new(None);
/// Name of the setup hotspot while it is open.
pub static HOTSPOT: Shared<Option<String<32>>> = Shared::new(None);

/// The web server asks for a new scan; the `connection` task owns the radio
/// and answers at its next wait (not while it connects).
pub static SCAN_REQUEST: Signal<CriticalSectionRawMutex, ()> = Signal::new();

/// What the last scan found.
#[derive(Clone, Debug)]
pub struct ScanList {
    /// Strongest first.
    pub list: Vec<Nearby, MAX_NEARBY>,
    /// When the list was taken; `None` while no scan has worked yet.
    pub taken: Option<Instant>,
    /// Counts the scans, failed ones too; a request is done when it is higher
    /// than before.
    pub generation: u32,
    /// The latest scan failed (`list` and `taken` are from an earlier one).
    pub failed: bool,
}

/// The latest scan, `None` before the first one.
pub static SCAN: Shared<Option<ScanList>> = Shared::new(None);

/// Starts the radio. Call it first thing at boot, while the backlight is
/// dark and the gas sensor's heater is still off: the full calibration on
/// the very first start draws a current peak that otherwise cut the CYD's
/// USB supply. Later starts restore the saved calibration (see
/// [`crate::phy_cal`]).
pub fn start_radio(device: WIFI<'static>) -> Option<WifiController<'static>> {
    let restored = settings::with_flash(phy_cal::restore).unwrap_or(false);
    match WifiController::new(device, ControllerConfig::default()) {
        Ok(c) => {
            if !restored {
                settings::with_flash(phy_cal::save);
            }
            Some(c)
        }
        Err(e) => {
            warn!("WiFi: radio did not start: {e:?}");
            None
        }
    }
}

/// Hotspot name from the end of the access point's MAC address.
#[must_use]
pub fn hotspot_name(mac: [u8; 6]) -> String<32> {
    let mut s = String::new();
    let _ = write!(s, "CYD-Air-{:02X}{:02X}", mac[4], mac[5]);
    s
}

/// Keeps the station connected and opens the hotspot when needed. A change
/// of the network list on the settings page takes effect right away.
#[embassy_executor::task]
pub async fn connection(mut controller: WifiController<'static>, hotspot: String<32>) {
    let ap = || {
        AccessPointConfig::default()
            .with_ssid(
                hotspot
                    .as_str()
                    .try_into()
                    .expect("hotspot name is a valid SSID"),
            )
            .with_authentication(AuthenticationMethodConfig::Open)
    };
    let mut backoff = Backoff::new(5_000, 60_000);
    // The saved networks have been unreachable since then.
    let mut fallback = Fallback::new(FALLBACK_AFTER_MS, Instant::now().as_millis());
    loop {
        let networks = settings::with(|s| s.networks.clone());
        if networks.is_empty() {
            info!("WiFi: no network configured, opening the setup hotspot {hotspot}");
            // Station and access point together: ESP-IDF scans only with a
            // station. It has no name and nobody calls `connect`, so it
            // never joins anything.
            apply(
                &mut controller,
                &Config::AccessPointStation(StationConfig::default(), ap()),
            );
            HOTSPOT.set(Some(hotspot.clone()));
            idle(&mut controller, None).await;
            backoff.reset();
            fallback.restart(Instant::now().as_millis());
            continue;
        }
        if fallback.is_due(Instant::now().as_millis(), HOTSPOT.get().is_some()) {
            warn!("WiFi: no configured network reachable, opening the setup hotspot {hotspot}");
            HOTSPOT.set(Some(hotspot.clone()));
            // Open it right away, even if no network is in range; station
            // and access point together, so scans keep working.
            if let Some(station) = station_config(&networks[0]) {
                apply(&mut controller, &Config::AccessPointStation(station, ap()));
            }
        }
        let Some(network) = strongest(&mut controller, &networks).await else {
            let cap = fallback_deadline(&fallback);
            if wait(
                &mut controller,
                &mut backoff,
                cap,
                "none of the configured networks in range",
            )
            .await
            {
                fallback.restart(Instant::now().as_millis());
            }
            continue;
        };
        let Some(station) = station_config(&network) else {
            warn!("WiFi: settings for {} are not valid", network.ssid);
            let cap = fallback_deadline(&fallback);
            if wait(&mut controller, &mut backoff, cap, "invalid network").await {
                fallback.restart(Instant::now().as_millis());
            }
            continue;
        };
        let config = if HOTSPOT.get().is_some() {
            Config::AccessPointStation(station, ap())
        } else {
            Config::Station(station)
        };
        apply(&mut controller, &config);

        info!("WiFi: connecting to {}", network.ssid);
        if let Err(e) = controller.connect_async().await {
            warn!("WiFi: {e:?}");
            let cap = fallback_deadline(&fallback);
            if wait(&mut controller, &mut backoff, cap, "connecting failed").await {
                fallback.restart(Instant::now().as_millis());
            }
            continue;
        }
        if HOTSPOT.get().is_some() {
            // Reached a configured network: close the hotspot (costs one
            // reconnect).
            info!(
                "WiFi: {} is reachable, closing the setup hotspot",
                network.ssid
            );
            HOTSPOT.set(None);
            // The wait for the next fallback starts now; with the old moment
            // the loop would open the hotspot again at once.
            fallback.restart(Instant::now().as_millis());
            let _ = controller.disconnect_async().await;
            continue;
        }
        info!("WiFi: connected to {}", network.ssid);
        LINK.set(true);
        backoff.reset();
        // A request left over from the connect attempt would scan during DHCP.
        SCAN_REQUEST.reset();
        loop {
            let rssi = controller.rssi().ok().map(|r| r.clamp(-127, 0) as i8);
            SIGNAL.set(rssi.map(|r| (network.ssid.clone(), r)));
            match select4(
                controller.wait_for_disconnect_async(),
                Timer::after(Duration::from_secs(15)),
                settings::WIFI_CHANGED.wait(),
                SCAN_REQUEST.wait(),
            )
            .await
            {
                Either4::First(reason) => {
                    warn!("WiFi: disconnected ({reason:?})");
                    break;
                }
                Either4::Second(()) => {}
                Either4::Third(()) => {
                    let still_valid = settings::with(|s| s.networks.contains(&network));
                    if !still_valid {
                        info!(
                            "WiFi: {} was changed or removed, reconnecting",
                            network.ssid
                        );
                        let _ = controller.disconnect_async().await;
                        break;
                    }
                }
                Either4::Fourth(()) => {
                    scan(&mut controller).await;
                }
            }
        }
        LINK.set(false);
        SIGNAL.set(None);
        ADDRESS.set(None);
        fallback.restart(Instant::now().as_millis());
    }
}

fn apply(controller: &mut WifiController<'static>, config: &Config) {
    if let Err(e) = controller.set_config(config) {
        warn!("WiFi: configuration rejected: {e:?}");
    }
    let _ = controller.set_max_tx_power(TX_POWER);
}

/// Waits for the next try, serving scan requests meanwhile; returns early
/// with `true` when the network list changed. `cap` is the moment the
/// hotspot is due to open: the wait never goes past it.
async fn wait(
    controller: &mut WifiController<'static>,
    backoff: &mut Backoff,
    cap: Option<Instant>,
    why: &str,
) -> bool {
    let ms = backoff.next();
    warn!("WiFi: {why}, next try in {} s", ms / 1000);
    let mut until = Instant::now() + Duration::from_millis(ms);
    if let Some(cap) = cap {
        until = until.min(cap);
    }
    let changed = idle(controller, Some(until)).await;
    if changed {
        backoff.reset();
    }
    changed
}

/// When the hotspot is due to open, while it is closed.
fn fallback_deadline(fallback: &Fallback) -> Option<Instant> {
    fallback
        .deadline_ms(HOTSPOT.get().is_some())
        .map(Instant::from_millis)
}

/// Sleeps until `until` (for ever with `None`) and scans whenever the web
/// server asks. `true` if the network list changed meanwhile.
async fn idle(controller: &mut WifiController<'static>, until: Option<Instant>) -> bool {
    loop {
        let timer = async {
            match until {
                Some(t) => Timer::at(t).await,
                None => core::future::pending().await,
            }
        };
        match select3(timer, settings::WIFI_CHANGED.wait(), SCAN_REQUEST.wait()).await {
            Either3::First(()) => return false,
            Either3::Second(()) => return true,
            Either3::Third(()) => {
                scan(controller).await;
            }
        }
    }
}

fn station_config(network: &Network) -> Option<StationConfig> {
    let auth = if network.password.is_empty() {
        AuthenticationMethodConfig::Open
    } else {
        AuthenticationMethodConfig::Wpa2Personal(network.password.as_str().try_into().ok()?)
    };
    Some(
        StationConfig::default()
            .with_ssid(network.ssid.as_str().try_into().ok()?)
            .with_authentication(auth),
    )
}

/// The configured network with the best signal, if any is in range. With a
/// single network the scan is skipped: the driver finds it by name.
async fn strongest(
    controller: &mut WifiController<'static>,
    networks: &[Network],
) -> Option<Network> {
    if let [only] = networks {
        return Some(only.clone());
    }
    let found = scan(controller).await?;
    networks
        .iter()
        .filter_map(|n| {
            found
                .iter()
                .filter(|(ssid, _)| ssid.as_str() == n.ssid.as_str())
                .map(|(_, rssi)| *rssi)
                .max()
                .map(|rssi| (rssi, n))
        })
        .max_by_key(|(rssi, _)| *rssi)
        .map(|(rssi, n)| {
            info!("WiFi: {} has the best signal ({rssi} dBm)", n.ssid);
            n.clone()
        })
}

/// The access point's name, unless the driver cut it: `as_str` stops at the
/// first byte that is not UTF-8 (or a NUL), which would show or save a name
/// that is not the network's.
fn name(ap: &esp_radio::wifi::ap::AccessPointInfo) -> Option<&str> {
    let name = ap.ssid.as_str();
    (name.len() == ap.ssid.len()).then_some(name)
}

/// Scans, publishes the list for the settings page and returns every access
/// point found (`None` if the scan failed, which is published too).
async fn scan(controller: &mut WifiController<'static>) -> Option<Vec<(String<32>, i8), SCAN_MAX>> {
    let found = match controller
        .scan_async(&ScanConfig::default().with_max(SCAN_MAX))
        .await
    {
        Ok(found) => found,
        Err(e) => {
            warn!("WiFi: scan failed: {e:?}");
            // Whoever waits for the result must not wait for the timeout, and
            // the page says the search failed.
            let before = SCAN.get();
            SCAN.set(Some(ScanList {
                list: before.as_ref().map(|s| s.list.clone()).unwrap_or_default(),
                taken: before.as_ref().and_then(|s| s.taken),
                generation: before.as_ref().map_or(1, |s| s.generation.wrapping_add(1)),
                failed: true,
            }));
            return None;
        }
    };
    let list = nearby::build(found.iter().filter_map(|ap| {
        Some((
            name(ap)?.as_bytes(),
            ap.signal_strength,
            kind(ap.auth_method),
        ))
    }));
    info!(
        "WiFi: scan found {} access points, {} networks listed",
        found.len(),
        list.len()
    );
    let generation = SCAN.get().map_or(1, |s| s.generation.wrapping_add(1));
    SCAN.set(Some(ScanList {
        list,
        taken: Some(Instant::now()),
        generation,
        failed: false,
    }));
    Some(
        found
            .iter()
            .filter_map(|ap| Some((String::try_from(name(ap)?).ok()?, ap.signal_strength)))
            .collect(),
    )
}

/// What joining a network takes. Only open and WPA2/WPA3 personal networks
/// can be joined with a name and a password (the station's minimum is WPA2,
/// see `station_config`); anything else, WPA1 and unknown included, cannot.
fn kind(method: Option<AuthenticationMethod>) -> Kind {
    use AuthenticationMethod as A;
    match method {
        Some(A::None) => Kind::Open,
        Some(
            A::Wpa2Personal
            | A::WpaWpa2Personal
            | A::Wpa3Personal
            | A::Wpa2Wpa3Personal
            | A::Wpa3ExtPsk
            | A::Wpa3ExtPskMixed,
        ) => Kind::Password,
        _ => Kind::Unsupported,
    }
}

/// Drives one IP stack (station or hotspot).
#[embassy_executor::task(pool_size = 2)]
pub async fn stack(mut runner: Runner<'static, Interface>) {
    runner.run().await
}
