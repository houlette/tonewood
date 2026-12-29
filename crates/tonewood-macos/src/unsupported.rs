//! Stand-ins off macOS. The session types are uninhabited, so their methods
//! can never run.

use std::convert::Infallible;

use tonewood_kernel::session::{Fault, SessionController};
use tonewood_kernel::{MidiPortInput, PortAction, SourceInfo};

use crate::{DeviceInfo, Error, HardwareConfig, Result};

pub fn devices() -> Result<Vec<DeviceInfo>> {
    Err(Error::Unsupported)
}

pub fn midi_sources() -> Result<Vec<SourceInfo>> {
    Err(Error::Unsupported)
}

/// The host clock in nanoseconds; zero off macOS.
pub fn host_time_ns() -> u64 {
    0
}

pub struct HardwareSession(Infallible);

impl HardwareSession {
    pub fn open(_config: HardwareConfig) -> Result<Self> {
        Err(Error::Unsupported)
    }

    pub fn controller(&mut self) -> &mut SessionController {
        match self.0 {}
    }

    pub fn info(&self) -> &DeviceInfo {
        match self.0 {}
    }

    pub fn poll(&mut self) -> Option<Fault> {
        match self.0 {}
    }

    pub fn stop(&mut self) {
        match self.0 {}
    }
}

pub struct MidiHub(Infallible);

impl MidiHub {
    pub fn start(_ports: Vec<MidiPortInput>) -> Result<Self> {
        Err(Error::Unsupported)
    }

    pub fn next_change(&self) -> Option<PortAction> {
        match self.0 {}
    }
}
