//! WiFi: the station joins the strongest configured network; the setup
//! hotspot opens when there is none, or while the configured networks stay
//! unreachable.

use crate::{phy_cal, settings, state::Shared};
use core::fmt::Write as _;
use cyd_core::{settings::Network, time::Backoff};
use embassy_futures::select::{Either, Either3, select, select3};
use embassy_net::Runner;
use embassy_time::{Duration, Instant, Timer};
use esp_hal::peripherals::WIFI;
use esp_radio::wifi::{
    AuthenticationMethodConfig, Config, ControllerConfig, Interface, WifiController,
    ap::AccessPointConfig, scan::ScanConfig, sta::StationConfig,
};
use heapless::String;
use log::{info, warn};

/// 11 dBm on the 0.25 dBm scale. Full power browns out the CYD's regulator
/// on USB power and reboots the board.
const TX_POWER: i8 = 44;
/// The hotspot opens after the configured networks were unreachable this long.
const FALLBACK_AFTER: Duration = Duration::from_secs(5 * 60);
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
    let mut unreachable_since = Instant::now();
    loop {
        let networks = settings::with(|s| s.networks.clone());
        if networks.is_empty() {
            info!("WiFi: no network configured, opening the setup hotspot {hotspot}");
            apply(&mut controller, &Config::AccessPoint(ap()));
            HOTSPOT.set(Some(hotspot.clone()));
            settings::WIFI_CHANGED.wait().await;
            backoff.reset();
            unreachable_since = Instant::now();
            continue;
        }
        if HOTSPOT.get().is_none() && unreachable_since.elapsed() > FALLBACK_AFTER {
            warn!("WiFi: no configured network reachable, opening the setup hotspot {hotspot}");
            HOTSPOT.set(Some(hotspot.clone()));
            // Open it right away, even if no network is in range; station
            // and access point together, so scans keep working.
            if let Some(station) = station_config(&networks[0]) {
                apply(&mut controller, &Config::AccessPointStation(station, ap()));
            }
        }
        let Some(network) = strongest(&mut controller, &networks).await else {
            if wait(&mut backoff, "none of the configured networks in range").await {
                unreachable_since = Instant::now();
            }
            continue;
        };
        let Some(station) = station_config(&network) else {
            warn!("WiFi: settings for {} are not valid", network.ssid);
            wait(&mut backoff, "invalid network").await;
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
            wait(&mut backoff, "connecting failed").await;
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
            let _ = controller.disconnect_async().await;
            continue;
        }
        info!("WiFi: connected to {}", network.ssid);
        LINK.set(true);
        backoff.reset();
        loop {
            let rssi = controller.rssi().ok().map(|r| r.clamp(-127, 0) as i8);
            SIGNAL.set(rssi.map(|r| (network.ssid.clone(), r)));
            match select3(
                controller.wait_for_disconnect_async(),
                Timer::after(Duration::from_secs(15)),
                settings::WIFI_CHANGED.wait(),
            )
            .await
            {
                Either3::First(reason) => {
                    warn!("WiFi: disconnected ({reason:?})");
                    break;
                }
                Either3::Second(()) => {}
                Either3::Third(()) => {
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
            }
        }
        LINK.set(false);
        SIGNAL.set(None);
        ADDRESS.set(None);
        unreachable_since = Instant::now();
    }
}

fn apply(controller: &mut WifiController<'static>, config: &Config) {
    if let Err(e) = controller.set_config(config) {
        warn!("WiFi: configuration rejected: {e:?}");
    }
    let _ = controller.set_max_tx_power(TX_POWER);
}

/// Waits for the next try; returns early with `true` when the network list
/// changed meanwhile.
async fn wait(backoff: &mut Backoff, why: &str) -> bool {
    let ms = backoff.next();
    warn!("WiFi: {why}, next try in {} s", ms / 1000);
    match select(
        Timer::after(Duration::from_millis(ms)),
        settings::WIFI_CHANGED.wait(),
    )
    .await
    {
        Either::First(()) => false,
        Either::Second(()) => {
            backoff.reset();
            true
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
    let found = match controller
        .scan_async(&ScanConfig::default().with_max(20))
        .await
    {
        Ok(found) => found,
        Err(e) => {
            warn!("WiFi: scan failed: {e:?}");
            return None;
        }
    };
    networks
        .iter()
        .filter_map(|n| {
            found
                .iter()
                .filter(|ap| ap.ssid.as_str() == n.ssid.as_str())
                .map(|ap| ap.signal_strength)
                .max()
                .map(|rssi| (rssi, n))
        })
        .max_by_key(|(rssi, _)| *rssi)
        .map(|(rssi, n)| {
            info!("WiFi: {} has the best signal ({rssi} dBm)", n.ssid);
            n.clone()
        })
}

/// Drives one IP stack (station or hotspot).
#[embassy_executor::task(pool_size = 2)]
pub async fn stack(mut runner: Runner<'static, Interface>) {
    runner.run().await
}
