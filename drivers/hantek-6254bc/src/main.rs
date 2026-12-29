//! DenLab driver for the oscilloscope Hantek 6254BC.
//!
//! The library `hantek6xx4-lib` speaks to the instrument. This driver chooses
//! the instrument, translates the settings and converts the samples to volts.
//! It never writes to the memories of the instrument.
//!
//! @relation(INS-026, scope=file)

mod scope;
mod usb;

use std::process::ExitCode;

use denlab_core::driver::{self, Config, Failure, Oscilloscope};
use denlab_core::protocol as pb;
use hantek6xx4_lib::UsbTransport;

struct Hantek(scope::Scope<UsbTransport>);

impl Oscilloscope for Hantek {
    fn connect(config: &Config) -> Result<(Self, pb::Connected), Failure> {
        let device = usb::find(config.connection.as_ref())?;
        let transport = UsbTransport::open_device(device).map_err(scope::failure)?;
        let scope = scope::Scope::new(transport)?;
        let info = scope.info();
        Ok((Self(scope), info))
    }

    fn read(&mut self) -> Result<(), Failure> {
        self.0.read()
    }

    fn capture(&mut self, settings: &pb::Capture) -> Result<pb::Waveforms, Failure> {
        self.0.capture(settings)
    }
}

fn main() -> ExitCode {
    // The service adds the mode as the last argument.
    let mode = std::env::args().next_back().unwrap_or_default();
    driver::oscilloscope::<Hantek>(&mode)
}
