//! WiFi station: joins the strongest configured network and reconnects
//! with backoff.

use crate::{
    phy_cal,
    secrets::{self, Network},
    state::Shared,
};
use cyd_core::time::Backoff;
use embassy_net::Runner;
use embassy_time::{Duration, Timer};
use esp_hal::peripherals::{FLASH, WIFI};
use esp_radio::wifi::{
    AuthenticationMethodConfig, Config, ControllerConfig, Interface, WifiController,
    scan::ScanConfig, sta::StationConfig,
};
use esp_storage::FlashStorage;
use log::{info, warn};

/// 11 dBm on the 0.25 dBm scale. Full power browns out the CYD's regulator
/// on USB power and reboots the board.
const TX_POWER: i8 = 44;

/// The WiFi link is up (associated); says nothing about the internet.
pub static LINK: Shared<bool> = Shared::new(false);

/// Starts the radio. Call it first thing at boot, while the backlight is
/// dark and the gas sensor's heater is still off: the full calibration on
/// the very first start draws a current peak that otherwise cut the CYD's
/// USB supply. Later starts restore the saved calibration (see
/// [`crate::phy_cal`]).
pub fn start_radio(
    device: WIFI<'static>,
    flash: FLASH<'static>,
) -> Option<WifiController<'static>> {
    if secrets::WIFI.is_empty() {
        warn!("WiFi: no network in secrets.toml, staying offline");
        return None;
    }
    let mut flash = FlashStorage::new(flash);
    let restored = phy_cal::restore(&mut flash);
    match WifiController::new(device, ControllerConfig::default()) {
        Ok(c) => {
            if !restored {
                phy_cal::save(&mut flash);
            }
            Some(c)
        }
        Err(e) => {
            warn!("WiFi: radio did not start: {e:?}");
            None
        }
    }
}

/// Keeps the station connected forever.
#[embassy_executor::task]
pub async fn connection(mut controller: WifiController<'static>) {
    let mut backoff = Backoff::new(5_000, 300_000);
    loop {
        let Some(network) = strongest(&mut controller).await else {
            let wait = backoff.next();
            warn!(
                "WiFi: none of the configured networks in range, next scan in {} s",
                wait / 1000
            );
            Timer::after(Duration::from_millis(wait)).await;
            continue;
        };
        let auth = if network.password.is_empty() {
            AuthenticationMethodConfig::Open
        } else {
            match network.password.try_into() {
                Ok(p) => AuthenticationMethodConfig::Wpa2Personal(p),
                Err(_) => {
                    warn!("WiFi: password of {} is not valid", network.ssid);
                    return;
                }
            }
        };
        let Ok(ssid) = network.ssid.try_into() else {
            warn!("WiFi: SSID {} is not valid", network.ssid);
            return;
        };
        let config = Config::Station(
            StationConfig::default()
                .with_ssid(ssid)
                .with_authentication(auth),
        );
        if let Err(e) = controller.set_config(&config) {
            warn!("WiFi: configuration rejected: {e:?}");
        }
        let _ = controller.set_max_tx_power(TX_POWER);

        info!("WiFi: connecting to {}", network.ssid);
        match controller.connect_async().await {
            Ok(_) => {
                info!("WiFi: connected to {}", network.ssid);
                LINK.set(true);
                backoff.reset();
                let reason = controller.wait_for_disconnect_async().await;
                LINK.set(false);
                warn!("WiFi: disconnected ({reason:?})");
            }
            Err(e) => {
                let wait = backoff.next();
                warn!(
                    "WiFi: connecting failed ({e:?}), retry in {} s",
                    wait / 1000
                );
                Timer::after(Duration::from_millis(wait)).await;
            }
        }
    }
}

/// The configured network with the best signal, if any is in range. With a
/// single network the scan is skipped: the driver finds it by name.
async fn strongest(controller: &mut WifiController<'static>) -> Option<Network> {
    if let [only] = secrets::WIFI {
        return Some(*only);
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
    secrets::WIFI
        .iter()
        .filter_map(|n| {
            found
                .iter()
                .filter(|ap| ap.ssid.as_str() == n.ssid)
                .map(|ap| ap.signal_strength)
                .max()
                .map(|rssi| (rssi, *n))
        })
        .max_by_key(|(rssi, _)| *rssi)
        .map(|(rssi, n)| {
            info!("WiFi: {} has the best signal ({rssi} dBm)", n.ssid);
            n
        })
}

/// Drives the IP stack.
#[embassy_executor::task]
pub async fn stack(mut runner: Runner<'static, Interface>) {
    runner.run().await
}
