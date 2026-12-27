//! Frames on a TCP connection: two bytes of length, then as much. Before the two sides know each other a whole
//! exchange has a deadline ([`Greeting`]); afterwards each frame is a record, encrypted ([`Sealer`], [`Opener`]).

use std::io::{self, ErrorKind, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};

use snow::StatelessTransportState;

/// The longest frame, which the two bytes of its length and the encryption can both hold.
const MAX_FRAME: usize = 65_535;
/// How often who waits for a frame looks at everything else.
pub(crate) const LOOK: Duration = Duration::from_millis(100);

/// A connection on which nobody is trusted yet.
pub(crate) struct Greeting {
    pub stream: TcpStream,
    deadline: Instant,
}

impl Greeting {
    pub fn new(stream: TcpStream, limit: Duration) -> io::Result<Self> {
        // (On Windows it has this from the listener.)
        stream.set_nonblocking(false)?;
        stream.set_nodelay(true)?;
        Ok(Self { stream, deadline: Instant::now() + limit })
    }

    fn left(&self) -> io::Result<Duration> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() { Err(ErrorKind::TimedOut.into()) } else { Ok(left) }
    }

    pub fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.stream.set_write_timeout(Some(self.left()?))?;
        self.stream.write_all(bytes)
    }

    pub fn read(&mut self, mut buffer: &mut [u8]) -> io::Result<()> {
        // The deadline is that of all of it, however small the pieces it comes in.
        while !buffer.is_empty() {
            self.stream.set_read_timeout(Some(self.left()?))?;
            match self.stream.read(buffer) {
                Ok(0) => return Err(ErrorKind::UnexpectedEof.into()),
                Ok(length) => buffer = &mut buffer[length..],
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    pub fn send_frame(&mut self, bytes: &[u8]) -> io::Result<()> {
        let length = u16::try_from(bytes.len()).map_err(|_| ErrorKind::InvalidInput)?;
        self.send(&[&length.to_be_bytes(), bytes].concat())
    }

    /// A frame of at most `limit` bytes.
    pub fn read_frame(&mut self, limit: usize) -> io::Result<Vec<u8>> {
        let mut length = [0; 2];
        self.read(&mut length)?;
        let length = usize::from(u16::from_be_bytes(length));
        if length > limit {
            return Err(ErrorKind::InvalidData.into());
        }
        let mut frame = vec![0; length];
        self.read(&mut frame)?;
        Ok(frame)
    }

    /// Ends it so that what was sent last still arrives: closed with something unread, it could be lost.
    pub fn end(mut self) {
        let _ = self.stream.shutdown(Shutdown::Write);
        self.deadline = self.deadline.min(Instant::now() + Duration::from_secs(1));
        let mut rest = [0; 256];
        for _ in 0..64 {
            if self.read(&mut rest).is_err() {
                break;
            }
        }
    }

    /// Both ends of the connection once the peer is known; `greeted` records have gone each way. A peer that takes
    /// nothing for `patience` ends it.
    pub fn split(
        self,
        noise: StatelessTransportState,
        greeted: u64,
        patience: Option<Duration>,
    ) -> io::Result<(Sealer, Opener)> {
        self.stream.set_read_timeout(Some(LOOK))?;
        self.stream.set_write_timeout(patience)?;
        let noise = Arc::new(noise);
        let sealer = Sealer {
            stream: self.stream.try_clone()?,
            noise: noise.clone(),
            number: greeted,
            frame: Vec::new(),
        };
        let opener = Opener {
            stream: self.stream,
            noise,
            number: greeted,
            frame: vec![0; 2 + MAX_FRAME],
            filled: 0,
            record: vec![0; MAX_FRAME],
        };
        Ok((sealer, opener))
    }
}

pub(crate) struct Sealer {
    pub stream: TcpStream,
    noise: Arc<StatelessTransportState>,
    number: u64,
    frame: Vec<u8>,
}

impl Sealer {
    /// Fails if the peer does not take it; the connection is of no use then.
    pub fn send(&mut self, record: &[u8]) -> io::Result<()> {
        self.frame.resize(2 + MAX_FRAME, 0);
        let sealed = self.noise.write_message(self.number, record, &mut self.frame[2..]);
        let length = sealed.map_err(|_| ErrorKind::InvalidInput)?;
        self.number += 1;
        self.frame[..2].copy_from_slice(&(length as u16).to_be_bytes());
        self.stream.write_all(&self.frame[..2 + length])
    }
}

pub(crate) struct Opener {
    stream: TcpStream,
    noise: Arc<StatelessTransportState>,
    number: u64,
    /// The frame being read, with its length.
    frame: Vec<u8>,
    filled: usize,
    record: Vec<u8>,
}

impl Opener {
    /// The next record; `None` if it has not come within [`LOOK`]. [`ErrorKind::InvalidData`] is one the peer has not
    /// made, any other error the end of the connection.
    pub fn read(&mut self) -> io::Result<Option<&[u8]>> {
        loop {
            let length = usize::from(u16::from_be_bytes([self.frame[0], self.frame[1]]));
            let whole = if self.filled < 2 { 2 } else { 2 + length };
            if self.filled >= 2 && self.filled == whole {
                self.filled = 0;
                let opened = self.noise.read_message(self.number, &self.frame[2..whole], &mut self.record);
                let length = opened.map_err(|_| ErrorKind::InvalidData)?;
                self.number += 1;
                return Ok(Some(&self.record[..length]));
            }
            match self.stream.read(&mut self.frame[self.filled..whole]) {
                Ok(0) => return Err(ErrorKind::UnexpectedEof.into()),
                Ok(length) => self.filled += length,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => return Ok(None),
                Err(e) => return Err(e),
            }
        }
    }
}
