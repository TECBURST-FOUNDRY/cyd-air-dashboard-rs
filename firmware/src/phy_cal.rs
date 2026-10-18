//! Keeps the radio calibration across restarts, as ESP-IDF does.
//!
//! Without saved data the PHY runs a full calibration on every start. Its
//! current peak right after power-on cut the CYD's supply on USB and the
//! board restarted over and over. With the data restored, the radio only
//! calibrates partially.
//!
//! The data lives in the `phy_init` partition (4 KiB at 0xF000), which this
//! firmware does not use otherwise: magic, length, CRC-32, data.

use cyd_core::crc::crc32;
use esp_phy::{PHY_CALIBRATION_DATA_LENGTH, PhyCalibrationData};
use esp_storage::FlashStorage;
use log::{info, warn};

const OFFSET: u32 = 0xF000;
const MAGIC: [u8; 4] = *b"CYDP";
const HEADER: usize = 12;
const _: () = assert!(
    HEADER + PHY_CALIBRATION_DATA_LENGTH <= 4096,
    "does not fit the partition"
);

/// Hands saved calibration data to the PHY; `true` if there was any.
pub fn restore(flash: &mut FlashStorage<'_>) -> bool {
    let mut header = [0u8; HEADER];
    let mut data: PhyCalibrationData = [0; PHY_CALIBRATION_DATA_LENGTH];
    if flash.read(OFFSET, &mut header).is_err()
        || flash.read(OFFSET + HEADER as u32, &mut data).is_err()
    {
        return false;
    }
    let len = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
    let crc = u32::from_le_bytes([header[8], header[9], header[10], header[11]]);
    if header[..4] != MAGIC || len != PHY_CALIBRATION_DATA_LENGTH || crc32(&data) != crc {
        info!("Radio: no saved calibration, calibrating fully once");
        return false;
    }
    let ok = esp_phy::set_phy_calibration_data(&data).is_ok();
    if ok {
        info!("Radio: calibration restored");
    }
    ok
}

/// Saves the current calibration data if it differs from the saved copy.
pub fn save(flash: &mut FlashStorage<'_>) {
    let mut data: PhyCalibrationData = [0; PHY_CALIBRATION_DATA_LENGTH];
    if esp_phy::backup_phy_calibration_data(&mut data).is_err() {
        return;
    }
    let crc = crc32(&data);
    let mut saved = [0u8; HEADER];
    if flash.read(OFFSET, &mut saved).is_ok()
        && saved[..4] == MAGIC
        && saved[8..12] == crc.to_le_bytes()
    {
        return;
    }
    let mut header = [0u8; HEADER];
    header[..4].copy_from_slice(&MAGIC);
    header[4..8].copy_from_slice(&(PHY_CALIBRATION_DATA_LENGTH as u32).to_le_bytes());
    header[8..12].copy_from_slice(&crc.to_le_bytes());
    // Data first, header last: an interrupted write leaves no valid header.
    let result = flash
        .write(OFFSET, &[0xFF; HEADER])
        .and_then(|()| flash.write(OFFSET + HEADER as u32, &data))
        .and_then(|()| flash.write(OFFSET, &header));
    match result {
        Ok(()) => info!("Radio: calibration saved"),
        Err(e) => warn!("Radio: saving the calibration failed: {e:?}"),
    }
}
