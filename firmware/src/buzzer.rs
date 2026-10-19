//! Passive buzzer on GPIO26, driven by an LEDC PWM channel.

use crate::{
    settings,
    state::{SOUND, Sound},
};
use embassy_time::{Duration, Timer};
use esp_hal::ledc::{
    LowSpeed,
    channel::{Channel, ChannelIFace},
};

/// Plays the sounds requested through [`SOUND`].
#[embassy_executor::task]
pub async fn run(channel: Channel<'static, LowSpeed>) {
    loop {
        let sound = SOUND.wait().await;
        if sound == Sound::Alarm && !settings::with(|s| s.buzzer) {
            continue;
        }
        match sound {
            Sound::Click => beep(&channel, 15).await,
            Sound::Alarm => {
                log::info!("Alarm: open a window");
                for _ in 0..3 {
                    beep(&channel, 150).await;
                    Timer::after(Duration::from_millis(100)).await;
                }
            }
        }
    }
}

async fn beep(channel: &Channel<'static, LowSpeed>, ms: u64) {
    let _ = channel.set_duty(50);
    Timer::after(Duration::from_millis(ms)).await;
    let _ = channel.set_duty(0);
}
