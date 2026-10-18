//! Rating of indoor air, the ENS160 operating state and the alarm logic.
//!
//! Sources of the limits:
//!
//! * eCO2: outdoor air is about 420 ppm; the ASHRAE/REHVA traffic light
//!   (green up to 1000 ppm, yellow up to 2000, red above) refined to
//!   600 / 1000 / 1400 / 2000 ppm. The ENS160 *estimates* eCO2 from gases, it
//!   is not a real CO2 sensor, which is why the display says "estimated".
//! * TVOC: the German UBA steps of 0.3 / 1 / 3 mg/m3, which are the
//!   65 / 220 / 660 ppb of the ENS160 data sheet; unhealthy from 1500 ppb.

/// Overall rating of the indoor air, from best to worst.
///
/// The derived ordering follows the severity: `VeryGood < ... < VeryPoor`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AirLevel {
    /// Fresh air.
    VeryGood,
    /// Fine.
    Good,
    /// Getting stuffy; ventilate soon.
    Moderate,
    /// Stuffy; ventilate now.
    Poor,
    /// Unhealthy; open the windows.
    VeryPoor,
}

impl AirLevel {
    /// All levels, best first.
    pub const ALL: [Self; 5] = [Self::VeryGood, Self::Good, Self::Moderate, Self::Poor, Self::VeryPoor];

    /// Position in [`AirLevel::ALL`], `0` (very good) to `4` (very poor).
    /// Used to index per-level tables such as colours and strings.
    #[must_use]
    pub const fn position(self) -> usize {
        self as usize
    }

    /// The level as Grafana expects it: `1` (very good) to `5` (very poor).
    #[must_use]
    pub const fn index(self) -> u8 {
        self as u8 + 1
    }

    /// Level for a value against four ascending limits: below the first limit
    /// is the best level, at or above the last limit the worst.
    fn from_limits(value: u16, limits: [u16; 4]) -> Self {
        // The first limit that the value stays below decides the level.
        limits.iter().position(|limit| value < *limit).map_or(Self::VeryPoor, |index| Self::ALL[index])
    }
}

/// Rates an estimated CO2 concentration in ppm.
#[must_use]
pub fn rate_eco2(ppm: u16) -> AirLevel {
    AirLevel::from_limits(ppm, [600, 1000, 1400, 2000])
}

/// Rates a TVOC concentration in ppb.
#[must_use]
pub fn rate_tvoc(ppb: u16) -> AirLevel {
    AirLevel::from_limits(ppb, [65, 220, 660, 1500])
}

/// Rates the air from both gas values: the worse of the two ratings.
#[must_use]
pub fn rate_air(eco2_ppm: u16, tvoc_ppb: u16) -> AirLevel {
    rate_eco2(eco2_ppm).max(rate_tvoc(tvoc_ppb))
}

/// Operating state of the ENS160 gas sensor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SensorState {
    /// Normal operation; the gas values can be rated.
    Ok,
    /// Warming up after power-on (about 3 minutes).
    WarmUp,
    /// First start of a new sensor (about 1 hour of learning).
    StartUp,
    /// Invalid values or a read error.
    Invalid,
    /// The sensor was not found on the bus.
    Missing,
}

impl SensorState {
    /// `true` if the gas values may be rated and shown, i.e. in
    /// [`SensorState::Ok`] only.
    #[must_use]
    pub const fn usable(self) -> bool {
        matches!(self, Self::Ok)
    }
}

/// Derives the [`SensorState`] from the ENS160 `DEVICE_STATUS` register.
///
/// Bit 7 (`STATAS`) must be set for the sensor to be measuring, bit 6
/// (`STATER`) signals an error, bits 3..2 are the validity flag. `present` is
/// whether the sensor answered at all, `read_ok` whether the status read
/// succeeded.
#[must_use]
pub fn ens160_state(present: bool, read_ok: bool, status: u8) -> SensorState {
    if !present {
        return SensorState::Missing;
    }
    if !read_ok || status & 0x40 != 0 || status & 0x80 == 0 {
        return SensorState::Invalid;
    }
    match (status >> 2) & 0x03 {
        0 => SensorState::Ok,
        1 => SensorState::WarmUp,
        2 => SensorState::StartUp,
        _ => SensorState::Invalid,
    }
}

/// Saturation vapour pressure in hPa (Magnus formula after Sonntag 1990).
#[must_use]
pub fn saturation_vapor_pressure(temp_c: f32) -> f32 {
    6.112 * libm::expf(17.62 * temp_c / (243.12 + temp_c))
}

/// Converts a relative humidity measured at `t_measured` to the value at
/// `t_actual` (same amount of water vapour), clamped to 0..=100 %.
///
/// The AHT21 sits on a warm board and reads a few degrees too warm and
/// therefore too dry; this recovers the humidity of the room air.
#[must_use]
pub fn compensate_humidity(rh_measured: f32, t_measured: f32, t_actual: f32) -> f32 {
    let rh = rh_measured * saturation_vapor_pressure(t_measured) / saturation_vapor_pressure(t_actual);
    rh.clamp(0.0, 100.0)
}

/// Rating of the relative humidity of a room.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HumidityLevel {
    /// Below 30 %.
    TooDry,
    /// 30 % up to (excluding) 40 %.
    SlightlyDry,
    /// 40 % to 60 %.
    Ideal,
    /// Above 60 % up to 65 %.
    SlightlyHumid,
    /// Above 65 % (risk of mould).
    TooHumid,
}

impl HumidityLevel {
    /// Position in declaration order, `0` (too dry) to `4` (too humid).
    #[must_use]
    pub const fn position(self) -> usize {
        self as usize
    }
}

/// Rates a relative humidity in percent.
#[must_use]
pub fn rate_humidity(rh: f32) -> HumidityLevel {
    if rh < 30.0 {
        HumidityLevel::TooDry
    } else if rh < 40.0 {
        HumidityLevel::SlightlyDry
    } else if rh <= 60.0 {
        HumidityLevel::Ideal
    } else if rh <= 65.0 {
        HumidityLevel::SlightlyHumid
    } else {
        HumidityLevel::TooHumid
    }
}

/// Rating of a room temperature.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TempLevel {
    /// Below 17 degrees C.
    Cold,
    /// 17 degrees C up to (excluding) 20.
    Cool,
    /// 20 to 24 degrees C.
    Comfortable,
    /// Above 24 up to 27 degrees C.
    Warm,
    /// Above 27 degrees C.
    Hot,
}

impl TempLevel {
    /// Position in declaration order, `0` (cold) to `4` (hot).
    #[must_use]
    pub const fn position(self) -> usize {
        self as usize
    }
}

/// Rates a room temperature in degrees Celsius.
#[must_use]
pub fn rate_room_temp(temp_c: f32) -> TempLevel {
    if temp_c < 17.0 {
        TempLevel::Cold
    } else if temp_c < 20.0 {
        TempLevel::Cool
    } else if temp_c <= 24.0 {
        TempLevel::Comfortable
    } else if temp_c <= 27.0 {
        TempLevel::Warm
    } else {
        TempLevel::Hot
    }
}

/// Relative humidity above which the alarm warns (risk of mould).
pub const HUMIDITY_ALARM: f32 = 65.0;

/// The humidity alarm fires again only after the humidity has dropped below
/// this value (sensor noise around 65 %).
pub const HUMIDITY_REARM: f32 = 62.0;

/// Whether `hour` (0..=23) lies within the quiet hours `from..to`.
///
/// `to` is exclusive and the range may cross midnight (`22..7`). `from == to`
/// means there are no quiet hours, and an unknown time of day (`None`) is
/// never quiet.
#[must_use]
pub fn is_quiet_hour(hour: Option<u8>, from: u8, to: u8) -> bool {
    let Some(hour) = hour else {
        return false;
    };
    if from == to {
        return false;
    }
    if from < to { hour >= from && hour < to } else { hour >= from || hour < to }
}

/// Settings of the alarm.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AlarmConfig {
    /// Minimum time between two alarms in milliseconds.
    pub cooldown_ms: u64,
    /// First hour of the quiet period (`from == to` disables quiet hours).
    pub quiet_from: u8,
    /// End of the quiet period, exclusive.
    pub quiet_to: u8,
}

/// What the alarm looks at in each update.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AlarmInput {
    /// Current air rating (only meaningful if `air_usable`).
    pub level: AirLevel,
    /// The gas values are valid (see [`SensorState::usable`]).
    pub air_usable: bool,
    /// Current relative humidity in percent (only meaningful if
    /// `humidity_valid`).
    pub humidity: f32,
    /// The humidity value is valid.
    pub humidity_valid: bool,
}

impl Default for AlarmInput {
    fn default() -> Self {
        Self { level: AirLevel::VeryGood, air_usable: false, humidity: 0.0, humidity_valid: false }
    }
}

/// Decides when the buzzer sounds.
///
/// An alarm is due when the air becomes stuffy ([`AirLevel::Poor`]) or worse,
/// or when the humidity rises above [`HUMIDITY_ALARM`]. Each condition reports
/// once and again only after a clear improvement (hysteresis): the air must
/// be back at [`AirLevel::Moderate`] or better, the humidity below
/// [`HUMIDITY_REARM`]. An alarm held back by the cooldown or by quiet hours is
/// not consumed: it fires later, as long as the condition lasts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AlarmState {
    air_armed: bool,
    air_alarmed_level: AirLevel,
    humid_armed: bool,
    alarmed: bool,
    last_alarm_ms: u64,
}

impl Default for AlarmState {
    fn default() -> Self {
        Self::new()
    }
}

impl AlarmState {
    /// A fresh state: both conditions armed, nothing alarmed yet.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            air_armed: true,
            air_alarmed_level: AirLevel::VeryGood,
            humid_armed: true,
            alarmed: false,
            last_alarm_ms: 0,
        }
    }

    /// Feeds one measurement into the state machine; returns `true` if the
    /// alarm should sound now.
    ///
    /// `now_ms` is a monotonic millisecond clock, `hour` the local hour of
    /// day if the time is known.
    pub fn update(&mut self, input: AlarmInput, now_ms: u64, hour: Option<u8>, cfg: AlarmConfig) -> bool {
        // Re-arm as soon as things are clearly better.
        if input.air_usable && input.level <= AirLevel::Moderate {
            self.air_armed = true;
            self.air_alarmed_level = AirLevel::VeryGood;
        }
        if input.humidity_valid && input.humidity < HUMIDITY_REARM {
            self.humid_armed = true;
        }

        let air_due = input.air_usable
            && input.level >= AirLevel::Poor
            && (self.air_armed || input.level > self.air_alarmed_level);
        let humid_due = input.humidity_valid && input.humidity > HUMIDITY_ALARM && self.humid_armed;
        if !air_due && !humid_due {
            return false;
        }

        // Hold back without consuming the condition: it reports later.
        if self.alarmed && now_ms.saturating_sub(self.last_alarm_ms) < cfg.cooldown_ms {
            return false;
        }
        if is_quiet_hour(hour, cfg.quiet_from, cfg.quiet_to) {
            return false;
        }

        if air_due {
            self.air_armed = false;
            self.air_alarmed_level = input.level;
        }
        if humid_due {
            self.humid_armed = false;
        }
        self.alarmed = true;
        self.last_alarm_ms = now_ms;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // eCO2: ASHRAE/REHVA traffic light as fixed in the project (600/1000/1400/2000)
    #[test]
    fn eco2_boundaries() {
        assert_eq!(rate_eco2(400), AirLevel::VeryGood);
        assert_eq!(rate_eco2(599), AirLevel::VeryGood);
        assert_eq!(rate_eco2(600), AirLevel::Good);
        assert_eq!(rate_eco2(999), AirLevel::Good);
        assert_eq!(rate_eco2(1000), AirLevel::Moderate);
        assert_eq!(rate_eco2(1399), AirLevel::Moderate);
        assert_eq!(rate_eco2(1400), AirLevel::Poor);
        assert_eq!(rate_eco2(1999), AirLevel::Poor);
        assert_eq!(rate_eco2(2000), AirLevel::VeryPoor);
        assert_eq!(rate_eco2(65000), AirLevel::VeryPoor);
    }

    // TVOC: UBA steps 65/220/660 ppb, unhealthy from 1500 ppb
    #[test]
    fn tvoc_boundaries() {
        assert_eq!(rate_tvoc(0), AirLevel::VeryGood);
        assert_eq!(rate_tvoc(64), AirLevel::VeryGood);
        assert_eq!(rate_tvoc(65), AirLevel::Good);
        assert_eq!(rate_tvoc(220), AirLevel::Moderate);
        assert_eq!(rate_tvoc(660), AirLevel::Poor);
        assert_eq!(rate_tvoc(1499), AirLevel::Poor);
        assert_eq!(rate_tvoc(1500), AirLevel::VeryPoor);
    }

    #[test]
    fn combined_takes_worse_value() {
        assert_eq!(rate_air(500, 700), AirLevel::Poor); // TVOC is worse
        assert_eq!(rate_air(2100, 10), AirLevel::VeryPoor); // eCO2 is worse
        assert_eq!(rate_air(800, 20), AirLevel::Good);
        assert_eq!(rate_air(420, 20), AirLevel::VeryGood);
    }

    /// Grafana expects 1 (very good) to 5 (very poor).
    #[test]
    fn grafana_index_is_one_based() {
        assert_eq!(AirLevel::VeryGood.index(), 1);
        assert_eq!(AirLevel::VeryPoor.index(), 5);
        for (position, level) in AirLevel::ALL.iter().enumerate() {
            assert_eq!(level.position(), position);
            assert_eq!(usize::from(level.index()), position + 1);
        }
    }

    // Bit 7 STATAS, bit 6 STATER, bits 3..2 VALIDITY, bit 1 NEWDAT
    #[test]
    fn sensor_state_from_status() {
        assert_eq!(ens160_state(false, true, 0x82), SensorState::Missing);
        assert_eq!(ens160_state(true, true, 0x82), SensorState::Ok); // active, normal, new data
        assert_eq!(ens160_state(true, true, 0x80 | (1 << 2)), SensorState::WarmUp);
        assert_eq!(ens160_state(true, true, 0x80 | (2 << 2)), SensorState::StartUp);
        assert_eq!(ens160_state(true, true, 0x80 | (3 << 2)), SensorState::Invalid);
        assert_eq!(ens160_state(true, true, 0x80 | 0x40), SensorState::Invalid); // error bit
        assert_eq!(ens160_state(true, false, 0x82), SensorState::Invalid); // I2C read error
        assert_eq!(ens160_state(true, true, 0x02), SensorState::Invalid); // not measuring (STATAS missing)
        assert_eq!(ens160_state(true, true, 0x00), SensorState::Invalid);
    }

    #[test]
    fn only_ok_state_gives_rating() {
        assert!(SensorState::Ok.usable());
        assert!(!SensorState::WarmUp.usable());
        assert!(!SensorState::StartUp.usable());
        assert!(!SensorState::Invalid.usable());
        assert!(!SensorState::Missing.usable());
    }

    #[test]
    fn saturation_vapor_pressure_reference() {
        // Magnus (Sonntag 1990): 0 C -> 6.112 hPa, 20 C -> 23.37 hPa, 30 C -> 42.40 hPa
        assert!((saturation_vapor_pressure(0.0) - 6.112).abs() < 0.01);
        assert!((saturation_vapor_pressure(20.0) - 23.37).abs() < 0.1);
        assert!((saturation_vapor_pressure(30.0) - 42.40).abs() < 0.15);
    }

    #[test]
    fn humidity_compensation() {
        // Sensor reads 30.5 C / 30 % on the warm board, the room has 21 C:
        // e = 0.30 * 43.7 hPa = 13.1 hPa -> RH(21 C) = 13.1 / 24.9 = 52.7 %
        assert!((compensate_humidity(30.0, 30.5, 21.0) - 52.7).abs() < 0.5);
        // Without a temperature difference the value stays
        assert!((compensate_humidity(45.0, 22.0, 22.0) - 45.0).abs() < 0.01);
        // Never above 100 %, never below 0 %
        assert_eq!(compensate_humidity(90.0, 35.0, 15.0), 100.0);
        assert_eq!(compensate_humidity(-3.0, 25.0, 20.0), 0.0);
    }

    #[test]
    fn humidity_rating() {
        assert_eq!(rate_humidity(29.9), HumidityLevel::TooDry);
        assert_eq!(rate_humidity(30.0), HumidityLevel::SlightlyDry);
        assert_eq!(rate_humidity(40.0), HumidityLevel::Ideal);
        assert_eq!(rate_humidity(60.0), HumidityLevel::Ideal);
        assert_eq!(rate_humidity(60.5), HumidityLevel::SlightlyHumid);
        assert_eq!(rate_humidity(65.5), HumidityLevel::TooHumid);
    }

    #[test]
    fn room_temperature_rating() {
        assert_eq!(rate_room_temp(16.9), TempLevel::Cold);
        assert_eq!(rate_room_temp(17.0), TempLevel::Cool);
        assert_eq!(rate_room_temp(20.0), TempLevel::Comfortable);
        assert_eq!(rate_room_temp(24.0), TempLevel::Comfortable);
        assert_eq!(rate_room_temp(24.5), TempLevel::Warm);
        assert_eq!(rate_room_temp(27.5), TempLevel::Hot);
    }

    // Alarm: only on worsening, with cooldown and quiet hours
    const CFG: AlarmConfig = AlarmConfig { cooldown_ms: 300_000, quiet_from: 22, quiet_to: 7 };
    const NOON: Option<u8> = Some(12);

    fn air(level: AirLevel, usable: bool) -> AlarmInput {
        AlarmInput { level, air_usable: usable, humidity: 50.0, humidity_valid: true }
    }

    fn humid(rh: f32, valid: bool) -> AlarmInput {
        AlarmInput { humidity: rh, humidity_valid: valid, ..air(AirLevel::Good, true) }
    }

    #[test]
    fn alarm_on_worsening_only() {
        let mut a = AlarmState::new();
        assert!(!a.update(air(AirLevel::Good, true), 1000, NOON, CFG));
        assert!(a.update(air(AirLevel::Poor, true), 2000, NOON, CFG));
        // stays stuffy -> no further alarm
        assert!(!a.update(air(AirLevel::Poor, true), 400_000, NOON, CFG));
        // gets even worse, cooldown over -> alarm
        assert!(a.update(air(AirLevel::VeryPoor, true), 700_000, NOON, CFG));
    }

    #[test]
    fn alarm_respects_cooldown() {
        let mut a = AlarmState::new();
        assert!(a.update(air(AirLevel::Poor, true), 1000, NOON, CFG));
        assert!(!a.update(air(AirLevel::Good, true), 2000, NOON, CFG));
        // stuffy again, but within the 5 minutes
        assert!(!a.update(air(AirLevel::Poor, true), 3000, NOON, CFG));
        assert!(!a.update(air(AirLevel::Good, true), 4000, NOON, CFG));
        assert!(a.update(air(AirLevel::Poor, true), 1000 + 300_000, NOON, CFG));
    }

    /// An alarm held back by the cooldown fires later, as long as it stays bad.
    #[test]
    fn alarm_held_back_by_cooldown_fires_later() {
        let mut a = AlarmState::new();
        assert!(a.update(air(AirLevel::Poor, true), 1000, NOON, CFG));
        assert!(!a.update(air(AirLevel::VeryPoor, true), 2000, NOON, CFG));
        assert!(a.update(air(AirLevel::VeryPoor, true), 301_000, NOON, CFG));
        assert!(!a.update(air(AirLevel::VeryPoor, true), 700_000, NOON, CFG));
    }

    #[test]
    fn alarm_quiet_at_night() {
        let mut a = AlarmState::new();
        assert!(!a.update(air(AirLevel::Poor, true), 1000, Some(23), CFG));
        assert!(!a.update(air(AirLevel::Poor, true), 2000, Some(6), CFG));
        // quiet hours over, air still stuffy -> the alarm follows
        assert!(a.update(air(AirLevel::Poor, true), 3000, Some(7), CFG));
        assert!(is_quiet_hour(Some(22), 22, 7));
        assert!(is_quiet_hour(Some(0), 22, 7));
        assert!(!is_quiet_hour(Some(7), 22, 7));
        assert!(!is_quiet_hour(None, 22, 7)); // time unknown -> not quiet
        assert!(!is_quiet_hour(Some(3), 0, 0)); // quiet hours off
    }

    #[test]
    fn quiet_hours_within_one_day() {
        assert!(is_quiet_hour(Some(13), 12, 14));
        assert!(!is_quiet_hour(Some(14), 12, 14));
        assert!(!is_quiet_hour(Some(11), 12, 14));
    }

    /// Only when the air is back at "getting stuffy" at most can it alarm again.
    #[test]
    fn alarm_air_hysteresis() {
        let mut a = AlarmState::new();
        assert!(a.update(air(AirLevel::Poor, true), 1000, NOON, CFG));
        assert!(!a.update(air(AirLevel::Poor, false), 400_000, NOON, CFG)); // read error
        assert!(!a.update(air(AirLevel::Poor, true), 500_000, NOON, CFG)); // no new alarm
        assert!(!a.update(air(AirLevel::Moderate, true), 600_000, NOON, CFG));
        assert!(a.update(air(AirLevel::Poor, true), 700_000, NOON, CFG));
    }

    /// Too humid air (above 65 %) alarms; again only after dropping below 62 %.
    #[test]
    fn alarm_on_high_humidity_with_hysteresis() {
        let mut a = AlarmState::new();
        assert!(!a.update(humid(60.0, true), 1000, NOON, CFG));
        assert!(a.update(humid(66.0, true), 2000, NOON, CFG));
        assert!(!a.update(humid(66.0, true), 400_000, NOON, CFG)); // stays humid
        assert!(!a.update(humid(64.8, true), 500_000, NOON, CFG)); // hovers around 65 %
        assert!(!a.update(humid(65.2, true), 600_000, NOON, CFG));
        assert!(!a.update(humid(0.0, false), 650_000, NOON, CFG)); // read error does not re-arm
        assert!(!a.update(humid(66.0, true), 700_000, NOON, CFG));
        assert!(!a.update(humid(61.0, true), 800_000, NOON, CFG)); // clearly dropped
        assert!(a.update(humid(66.0, true), 900_000, NOON, CFG));

        // also without valid gas values (warm-up phase)
        let mut b = AlarmState::new();
        let input = AlarmInput { air_usable: false, ..humid(70.0, true) };
        assert!(b.update(input, 1000, NOON, CFG));
    }

    #[test]
    fn alarm_ignores_unusable_readings() {
        let mut a = AlarmState::new();
        assert!(!a.update(air(AirLevel::VeryPoor, false), 1000, NOON, CFG)); // warm-up phase
        assert!(a.update(air(AirLevel::Poor, true), 2000, NOON, CFG));
    }
}
