//! The user's settings: loaded from flash at boot, changed and saved by the
//! settings pages. Changes take effect right away: tasks read the current
//! values when they need them, and the WiFi task reconnects on a change of
//! the network list.
//!
//! Two 4 KiB slots in the `nvs` partition alternate, so a power cut while
//! saving keeps the previous settings (format in `cyd_core::settings`).
//! Nothing stored yet: the defaults from `config.toml` at build time.

use crate::state::Shared;
use core::cell::RefCell;
use cyd_core::{
    air::AlarmConfig,
    settings::{self, SLOT_SIZE, Settings},
};
use embassy_sync::{
    blocking_mutex::{Mutex, raw::CriticalSectionRawMutex},
    signal::Signal,
};
use esp_storage::FlashStorage;
use log::{info, warn};

/// The two slots (the `nvs` partition starts at 0x9000).
const SLOTS: [u32; 2] = [0x9000, 0xA000];

static SETTINGS: Mutex<CriticalSectionRawMutex, RefCell<Option<Settings>>> =
    Mutex::new(RefCell::new(None));
/// The network list changed: the WiFi task reconnects.
pub static WIFI_CHANGED: Signal<CriticalSectionRawMutex, ()> = Signal::new();
/// Weather key, location or language changed: the network jobs fetch again.
pub static ONLINE_CHANGED: Signal<CriticalSectionRawMutex, ()> = Signal::new();
/// Flash access after boot, for saving.
static FLASH: Mutex<CriticalSectionRawMutex, RefCell<Option<FlashStorage<'static>>>> =
    Mutex::new(RefCell::new(None));
/// Sequence number and slot index of the next save.
static NEXT: Shared<(u32, usize)> = Shared::new((1, 0));

/// Runs `f` on the current settings (no copy; keep `f` short, it runs in a
/// critical section).
///
/// # Panics
///
/// Before [`load`] ran, which `main` does first thing.
pub fn with<R>(f: impl FnOnce(&Settings) -> R) -> R {
    SETTINGS.lock(|s| f(s.borrow().as_ref().expect("settings are loaded at boot")))
}

/// A copy of the current settings (a few KiB: use [`with`] for single
/// values).
pub fn get() -> Settings {
    with(Settings::clone)
}

/// Reads the settings from flash and keeps the flash for [`save`] and
/// [`with_flash`].
pub fn load(mut flash: FlashStorage<'static>) {
    let mut buf = [0u8; SLOT_SIZE];
    let mut read = |offset: u32| {
        flash
            .read(offset, &mut buf)
            .ok()
            .and_then(|()| settings::read_slot(&buf))
    };
    let a = read(SLOTS[0]);
    let b = read(SLOTS[1]);
    let a_seq = a.as_ref().map(|(seq, _)| *seq);
    let value = match settings::newest(a, b) {
        Some((seq, s)) => {
            // The next save goes over the other, older slot.
            let next_slot = if a_seq == Some(seq) { 1 } else { 0 };
            NEXT.set((seq.wrapping_add(1), next_slot));
            info!("Settings: loaded (save #{seq})");
            s
        }
        None => {
            info!("Settings: none saved yet, using the built-in defaults");
            crate::defaults::settings()
        }
    };
    FLASH.lock(|f| *f.borrow_mut() = Some(flash));
    SETTINGS.lock(|s| *s.borrow_mut() = Some(value));
}

/// Runs `f` with the flash (for the radio calibration); `None` before
/// [`load`].
pub fn with_flash<R>(f: impl FnOnce(&mut FlashStorage<'static>) -> R) -> Option<R> {
    FLASH.lock(|cell| cell.borrow_mut().as_mut().map(f))
}

/// Why saving failed.
#[derive(Clone, Copy, Debug)]
pub enum SaveError {
    /// The settings do not fit a slot.
    TooLarge,
    /// Writing the flash failed.
    Flash,
}

/// Writes `new` into the older slot and puts it into effect. `wifi_changed`
/// makes the WiFi task reconnect.
pub fn save(new: Settings, wifi_changed: bool) -> Result<(), SaveError> {
    static BUF: Mutex<CriticalSectionRawMutex, RefCell<[u8; SLOT_SIZE]>> =
        Mutex::new(RefCell::new([0xFF; SLOT_SIZE]));
    let (seq, slot) = NEXT.get();
    BUF.lock(|buf| {
        let mut buf = buf.borrow_mut();
        settings::write_slot(&new, seq, &mut buf).map_err(|_| SaveError::TooLarge)?;
        FLASH.lock(|f| {
            let mut f = f.borrow_mut();
            let flash = f.as_mut().ok_or(SaveError::Flash)?;
            flash.write(SLOTS[slot], &buf[..]).map_err(|e| {
                warn!("Settings: flash write failed: {e:?}");
                SaveError::Flash
            })
        })
    })?;
    NEXT.set((seq.wrapping_add(1), 1 - slot));
    info!("Settings: saved (save #{seq})");
    let online_changed = with(|old| {
        old.owm_key != new.owm_key || old.location != new.location || old.lang != new.lang
    });
    SETTINGS.lock(|s| *s.borrow_mut() = Some(new));
    if wifi_changed {
        WIFI_CHANGED.signal(());
    }
    if online_changed {
        ONLINE_CHANGED.signal(());
    }
    Ok(())
}

/// Where the history goes, if InfluxDB is configured.
#[derive(Clone)]
pub struct InfluxServer {
    /// Host name or IPv4 address.
    pub host: heapless::String<96>,
    /// TCP port.
    pub port: u16,
    /// Organisation.
    pub org: heapless::String<32>,
    /// Bucket.
    pub bucket: heapless::String<32>,
    /// API token (never log it).
    pub token: heapless::String<128>,
}

/// The InfluxDB server from the current settings; `None` when the token is
/// empty (history off) or the URL is not usable.
pub fn influx_endpoint() -> Option<InfluxServer> {
    with(|s| {
        if s.influx.token.is_empty() {
            return None;
        }
        let (host, port) = settings::influx_endpoint(&s.influx.url)?;
        let mut h = heapless::String::new();
        h.push_str(host).ok()?;
        Some(InfluxServer {
            host: h,
            port,
            org: s.influx.org.clone(),
            bucket: s.influx.bucket.clone(),
            token: s.influx.token.clone(),
        })
    })
}

/// Alarm cooldown and the quiet hours from the settings.
pub fn alarm_config() -> AlarmConfig {
    with(|s| AlarmConfig {
        cooldown_ms: crate::config::ALARM_COOLDOWN.as_millis(),
        quiet_from: s.quiet_from,
        quiet_to: s.quiet_to,
    })
}
