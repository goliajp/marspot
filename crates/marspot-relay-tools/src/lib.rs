//! A device's side of a relayed call as a carrier the studio's link
//! layer reads and writes, for the probe and the tests.

use std::io;
use std::time::Duration;

use marspot_relay::wt_client::{DeviceRx, DeviceTx, Event};
use marspot_remote::link::{Got, Sink, Source};
use marspot_remote::relay::{link_message, link_put};
use marspot_remote_proto::relay::{LINK_DATA, LINK_PING, LINK_PONG, REFUSED};

pub struct DeviceSource {
    pub rx: DeviceRx,
    pub timeout: Duration,
}

pub struct DeviceSink(pub DeviceTx);

impl Source for DeviceSource {
    fn recv(&mut self) -> io::Result<Got> {
        match self.rx.recv(self.timeout)? {
            Event::Message(m) => link_message(&m),
            // a studio's refusal is an error that says it, as on a direct carrier
            Event::End(s) if s.message.starts_with(REFUSED) => Err(io::Error::new(io::ErrorKind::PermissionDenied, s.message)),
            Event::End(_) => Ok(Got::Closed),
        }
    }

    fn set_timeout(&mut self, t: Option<Duration>) -> io::Result<()> {
        self.timeout = t.unwrap_or(Duration::from_secs(3600));
        Ok(())
    }
}

impl Sink for DeviceSink {
    fn send(&mut self, m: &[u8]) -> io::Result<()> {
        self.0.send(&link_put(LINK_DATA, m))
    }

    fn ping(&mut self) -> io::Result<()> {
        self.0.send(&[LINK_PING])
    }

    fn pong(&mut self, payload: &[u8]) -> io::Result<()> {
        self.0.send(&link_put(LINK_PONG, payload))
    }

    fn close(&mut self) {
        self.0.close();
    }
}
