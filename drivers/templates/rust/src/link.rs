//! Lines of text over a serial port, or over TCP with `socket://HOST:PORT`, as
//! for the simulated instrument of the tests.

use std::io::{ErrorKind, Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use denlab_core::driver::Failure;
use serial2::SerialPort;

/// CHANGE: time until the instrument must have answered. It should do so much
/// faster: after 200 ms without a confirmation, the service switches off with
/// the switch-off function. That one needs an answer too, so do not make this
/// shorter than the slowest answer of the instrument.
pub const ANSWER_TIMEOUT: Duration = Duration::from_millis(300);
/// Longest wait of a single access to the port.
const ACCESS_TIMEOUT: Duration = Duration::from_millis(50);
/// The driver that has used the port before may just be ending.
const OPEN_TIMEOUT: Duration = Duration::from_secs(1);

trait Port: Read + Write + Send {}
impl<T: Read + Write + Send> Port for T {}

pub struct Link {
    port: Box<dyn Port>,
    received: Vec<u8>,
}

fn open(address: &str, baud_rate: u32) -> std::io::Result<Box<dyn Port>> {
    if let Some(address) = address.strip_prefix("socket://") {
        let stream = TcpStream::connect(address)?;
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(ACCESS_TIMEOUT))?;
        stream.set_write_timeout(Some(ANSWER_TIMEOUT))?;
        return Ok(Box::new(stream));
    }
    let mut port = SerialPort::open(address, baud_rate)?;
    port.set_read_timeout(ACCESS_TIMEOUT)?;
    port.set_write_timeout(ANSWER_TIMEOUT)?;
    Ok(Box::new(port))
}

impl Link {
    pub fn open(address: &str, baud_rate: u32) -> Result<Self, Failure> {
        let started = Instant::now();
        loop {
            match open(address, baud_rate) {
                Ok(port) => {
                    let received = Vec::new();
                    return Ok(Self { port, received });
                }
                Err(error) if started.elapsed() > OPEN_TIMEOUT => {
                    return Err(Failure::Lost(format!("cannot open {address}: {error}")));
                }
                Err(_) => std::thread::sleep(Duration::from_millis(10)),
            }
        }
    }

    pub fn send(&mut self, command: &str) -> Result<(), Failure> {
        self.port
            .write_all(format!("{command}\n").as_bytes())
            .map_err(lost)
    }

    /// Reads one line.
    ///
    /// Do not simply ask again after a timeout: the late answer would then be
    /// taken for the answer to the next question. After `Lost`, the service
    /// starts the driver again.
    pub fn receive(&mut self) -> Result<String, Failure> {
        let started = Instant::now();
        loop {
            if let Some(end) = self.received.iter().position(|byte| *byte == b'\n') {
                let line: Vec<u8> = self.received.drain(..=end).collect();
                return Ok(String::from_utf8_lossy(&line).trim().to_string());
            }
            if started.elapsed() > ANSWER_TIMEOUT {
                return Err(Failure::Lost("the instrument does not answer".into()));
            }
            let mut buffer = [0; 256];
            match self.port.read(&mut buffer) {
                Ok(0) => return Err(lost(ErrorKind::UnexpectedEof.into())),
                Ok(length) => self.received.extend(&buffer[..length]),
                Err(error)
                    if matches!(
                        error.kind(),
                        ErrorKind::TimedOut | ErrorKind::WouldBlock | ErrorKind::Interrupted
                    ) => {}
                Err(error) => return Err(lost(error)),
            }
        }
    }

    pub fn ask(&mut self, question: &str) -> Result<String, Failure> {
        self.send(question)?;
        self.receive()
    }
}

fn lost(error: std::io::Error) -> Failure {
    Failure::Lost(format!("the connection is lost: {error}"))
}
