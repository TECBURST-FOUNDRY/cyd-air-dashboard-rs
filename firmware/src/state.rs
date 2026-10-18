//! Values shared between tasks.
//!
//! A task takes a copy under a short critical section and works on that;
//! nobody holds a lock across an await.

use core::cell::RefCell;
use cyd_core::air::SensorState;
use cyd_ui::view::{Air, Climate};
use embassy_sync::{
    blocking_mutex::Mutex, blocking_mutex::raw::CriticalSectionRawMutex, signal::Signal,
};

/// Latest sensor readings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Readings {
    /// Room climate, corrected for self-heating.
    pub climate: Option<Climate>,
    /// Gas sensor.
    pub air: Air,
    /// The air is stuffy or worse: the screen shows the red frame.
    pub alarm: bool,
}

impl Readings {
    /// Before the first reading: the gas sensor is warming up.
    pub const BOOT: Self = Self {
        climate: None,
        air: Air {
            state: SensorState::WarmUp,
            eco2: 0,
            tvoc: 0,
            warmup_minutes_left: 3,
        },
        alarm: false,
    };
}

/// Shared cell for one value; readers get a copy.
pub struct Shared<T>(Mutex<CriticalSectionRawMutex, RefCell<T>>);

impl<T: Clone> Shared<T> {
    /// A cell holding `value`.
    pub const fn new(value: T) -> Self {
        Self(Mutex::new(RefCell::new(value)))
    }

    /// A copy of the current value.
    pub fn get(&self) -> T {
        self.0.lock(|c| c.borrow().clone())
    }

    /// Replaces the value.
    pub fn set(&self, value: T) {
        self.0.lock(|c| *c.borrow_mut() = value);
    }

    /// Changes the value in place.
    pub fn update(&self, f: impl FnOnce(&mut T)) {
        self.0.lock(|c| f(&mut c.borrow_mut()));
    }
}

/// Written by the sensor task, read by the display.
pub static READINGS: Shared<Readings> = Shared::new(Readings::BOOT);

/// Sounds for the buzzer task.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sound {
    /// Touch feedback.
    Click,
    /// Three beeps: open a window.
    Alarm,
}

/// Next sound to play (a newer request replaces one not yet played).
pub static SOUND: Signal<CriticalSectionRawMutex, Sound> = Signal::new();

/// An alarm went off: turn the backlight on so the warning is seen.
pub static WAKE: Signal<CriticalSectionRawMutex, ()> = Signal::new();
