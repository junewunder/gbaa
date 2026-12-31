//! The host a game built here is linked with. It is enough to build the
//! game, not to play it.
use runtime::hw::{Exit, Host, Hw, Native};
use runtime::platform::Frame;
use std::{convert::Infallible, process::ExitCode};

pub struct AnyHost(pub Box<dyn Host>);

impl Host for AnyHost {
    fn present(&mut self, frame: &Frame) -> Result<(), Exit> {
        self.0.present(frame)
    }

    fn keys(&mut self) -> u16 {
        self.0.keys()
    }
}

pub fn record<G: Native>(_: &Hw<G>, _: &[u8]) {}

pub fn main<G: Native<Host = AnyHost> + 'static>(
    name: &str,
    _guest: bool,
    _make: impl FnOnce(AnyHost) -> Box<G> + Send + 'static,
    _main: fn(&mut G) -> Result<Infallible, Exit>,
) -> ExitCode {
    eprintln!("{name}: this build has no screen to play on");
    ExitCode::FAILURE
}
