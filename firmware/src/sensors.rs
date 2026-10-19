//! ENS160 (eCO2, TVOC) and AHT21 (temperature, humidity) on I2C0, plus the
//! alarm decision.

use crate::{
    clock, config, settings,
    state::{READINGS, Readings, SOUND, Sound, WAKE},
};
use core::cell::RefCell;
use cyd_core::{
    aht21::{self as aht21_frame, ClimateReading},
    air::{self, AirLevel, AlarmInput, AlarmState, SensorState},
};
use cyd_drivers::{
    aht21::{self, Aht21},
    ens160::{self, Ens160, OpMode},
};
use cyd_ui::view::{Air, Climate};
use embassy_time::{Duration, Instant, Timer};
use embedded_hal_bus::i2c::RefCellDevice;
use esp_hal::{Blocking, delay::Delay, i2c::master::I2c};
use log::{info, warn};

type Bus<'a> = RefCellDevice<'a, I2c<'static, Blocking>>;

/// Reads both sensors forever and publishes [`Readings`].
#[embassy_executor::task]
pub async fn run(i2c: I2c<'static, Blocking>) {
    let bus = RefCell::new(i2c);
    let mut delay = Delay::new();

    let mut aht = match Aht21::new(RefCellDevice::new(&bus), &mut delay) {
        Ok(a) => Some(a),
        Err((_, e)) => {
            warn!("AHT21 not available: {e:?}");
            None
        }
    };
    let mut gas = [ens160::ADDRESS_HIGH, ens160::ADDRESS_LOW]
        .into_iter()
        .find_map(|a| Ens160::probe(RefCellDevice::new(&bus), a).ok())
        .map(GasSensor::new);
    match &mut gas {
        Some(g) => info!("ENS160 at {:#04x}", g.sensor.address()),
        None => warn!("ENS160 not found at 0x52 or 0x53"),
    }

    let mut alarm = AlarmState::new();
    loop {
        let raw = match &mut aht {
            Some(a) => read_climate(a).await,
            None => None,
        };
        let climate = raw.map(correct);
        let (state, eco2, tvoc) = match &mut gas {
            Some(g) => g.read(raw),
            None => (SensorState::Missing, 0, 0),
        };
        let level = air::rate_air(eco2, tvoc);
        let usable = state.usable();

        let input = AlarmInput {
            level,
            air_usable: usable,
            humidity: climate.map_or(0.0, |c| c.humidity),
            humidity_valid: climate.is_some(),
        };
        let hour = clock::local_now().map(|t| t.hour);
        if alarm.update(
            input,
            Instant::now().as_millis(),
            hour,
            settings::alarm_config(),
        ) {
            SOUND.signal(Sound::Alarm);
            WAKE.signal(());
        }

        READINGS.set(Readings {
            climate,
            air: Air {
                state,
                eco2,
                tvoc,
                warmup_minutes_left: warmup_minutes_left(state),
            },
            alarm: usable && level >= AirLevel::Poor,
        });
        if let Some(c) = climate {
            info!("Room {:.1} °C {:.0} %", c.temperature, c.humidity);
        }
        info!("Air {state:?}: eCO2 {eco2} ppm, TVOC {tvoc} ppb");

        let warming = matches!(state, SensorState::WarmUp | SensorState::StartUp);
        Timer::after(if warming {
            config::WARMUP_INTERVAL
        } else {
            config::SENSOR_INTERVAL
        })
        .await;
    }
}

/// One AHT21 measurement without blocking the other tasks.
async fn read_climate(aht: &mut Aht21<Bus<'_>>) -> Option<ClimateReading> {
    if let Err(e) = aht.trigger() {
        warn!("AHT21: {e:?}");
        return None;
    }
    Timer::after(Duration::from_millis(aht21::MEASURE_MS.into())).await;
    for _ in 0..=aht21::MAX_POLLS {
        match aht.read_frame() {
            Ok(Some(frame)) => {
                return aht21_frame::decode(&frame)
                    .inspect_err(|e| warn!("AHT21: {e}"))
                    .ok();
            }
            Ok(None) => Timer::after(Duration::from_millis(10)).await,
            Err(e) => {
                warn!("AHT21: {e:?}");
                return None;
            }
        }
    }
    warn!("AHT21: no answer in time");
    None
}

/// Removes the self-heating: same air, but the sensor is warmer, so the
/// relative humidity is converted to room temperature too.
fn correct(raw: ClimateReading) -> Climate {
    let temperature = raw.temperature + settings::with(|s| s.temp_offset);
    Climate {
        temperature,
        humidity: air::compensate_humidity(raw.humidity, raw.temperature, temperature),
    }
}

/// Minutes until the gas readings count, rounded up (0 when ready).
fn warmup_minutes_left(state: SensorState) -> u8 {
    let total = match state {
        SensorState::WarmUp => config::WARMUP,
        SensorState::StartUp => config::STARTUP,
        _ => return 0,
    };
    let left = total.as_secs().saturating_sub(Instant::now().as_secs());
    left.div_ceil(60).clamp(1, 60) as u8
}

/// The ENS160 with the bookkeeping that keeps stale values off the screen.
struct GasSensor<'a> {
    sensor: Ens160<Bus<'a>>,
    eco2: u16,
    tvoc: u16,
    last_data: Instant,
    last_restart: Option<Instant>,
}

impl<'a> GasSensor<'a> {
    fn new(mut sensor: Ens160<Bus<'a>>) -> Self {
        if let Err(e) = sensor.set_mode(OpMode::Standard) {
            warn!("ENS160: {e:?}");
        }
        Self {
            sensor,
            eco2: 0,
            tvoc: 0,
            last_data: Instant::now(),
            last_restart: None,
        }
    }

    /// Reads status and, if there is new data, eCO2 and TVOC.
    fn read(&mut self, climate: Option<ClimateReading>) -> (SensorState, u16, u16) {
        // Compensate with the conditions at the sensor itself: it sits in
        // the same warm air as the AHT21.
        if let Some(c) = climate {
            let _ = self.sensor.set_compensation(c.temperature, c.humidity);
        }
        let now = Instant::now();
        let status = self.sensor.status();
        let read_ok = status.is_ok();
        let status = status.unwrap_or(0);
        if read_ok
            && status & ens160::STATUS_NEWDAT != 0
            && let Ok(m) = self.sensor.measurement()
        {
            self.eco2 = m.eco2_ppm;
            self.tvoc = m.tvoc_ppb;
            self.last_data = now;
        }

        let mut state = air::ens160_state(true, read_ok, status);
        // A sensor that stopped delivering (e.g. reset on its own) must not
        // keep showing the last values as current.
        if state == SensorState::Ok && now - self.last_data > config::ENS160_SILENT {
            state = SensorState::Invalid;
        }
        if state == SensorState::Invalid
            && self
                .last_restart
                .is_none_or(|t| now - t > config::ENS160_RESTART)
        {
            self.last_restart = Some(now);
            warn!("ENS160: no valid data (status {status:#04x}), restarting the measurement");
            let _ = self.sensor.set_mode(OpMode::Idle);
            let _ = self.sensor.set_mode(OpMode::Standard);
        }
        (state, self.eco2, self.tvoc)
    }
}
