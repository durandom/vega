use super::*;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};

pub struct Client {
    stream: BufReader<UnixStream>,
    next_id: u64,
    events: std::collections::VecDeque<Event>,
    deadline: Option<Instant>,
}

impl Client {
    /// Connects and negotiates the schema. Never starts vegad.
    pub fn connect(path: &Path) -> io::Result<Self> {
        Self::connect_inner(path, None)
    }

    /// One deadline covers connect, hello and every subsequent call.
    pub fn connect_until(path: &Path, deadline: Instant) -> io::Result<Self> {
        Self::connect_inner(path, Some(deadline))
    }

    fn connect_inner(path: &Path, deadline: Option<Instant>) -> io::Result<Self> {
        let socket = socket2::Socket::new(socket2::Domain::UNIX, socket2::Type::STREAM, None)?;
        socket.connect_timeout(
            &socket2::SockAddr::unix(path)?,
            remaining(limit(deadline, Duration::from_secs(2)))?,
        )?;
        let fd: std::os::fd::OwnedFd = socket.into();
        let stream = UnixStream::from(fd);
        stream.set_read_timeout(Some(Duration::from_secs(7)))?;
        stream.set_write_timeout(Some(Duration::from_secs(2)))?;
        let mut client = Self {
            stream: BufReader::new(stream),
            next_id: 0,
            events: Default::default(),
            deadline,
        };
        let hello: Hello = serde_json::from_value(client.call("hello", empty_params())?)?;
        if hello.schema != SCHEMA {
            return Err(io::Error::other(
                "unsupported vegad API schema; upgrade vega",
            ));
        }
        Ok(client)
    }

    pub fn call(&mut self, method: &str, params: Value) -> io::Result<Value> {
        self.next_id += 1;
        let id = Value::from(self.next_id);
        let mut line = serde_json::to_vec(&Request {
            id: id.clone(),
            method: method.into(),
            params,
        })?;
        if line.len() > MAX_LINE {
            return Err(io::Error::other("API request exceeds line limit"));
        }
        line.push(b'\n');
        let deadline = limit(self.deadline, Duration::from_secs(2));
        let mut pending = line.as_slice();
        while !pending.is_empty() {
            self.stream
                .get_ref()
                .set_write_timeout(Some(remaining(deadline)?))?;
            let n = self.stream.get_mut().write(pending)?;
            if n == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "vegad disconnected",
                ));
            }
            pending = &pending[n..];
        }
        let deadline = limit(self.deadline, Duration::from_secs(7));
        loop {
            let value: Value = serde_json::from_slice(&self.line_until(deadline)?)?;
            if value.get("event").is_some() {
                if self.events.len() >= 32 {
                    return Err(io::Error::other("too many pending vegad events"));
                }
                self.events.push_back(serde_json::from_value(value)?);
                continue;
            }
            return match serde_json::from_value::<Reply>(value)? {
                Reply::Success { id: got, result } if got == id => Ok(result),
                Reply::Error { id: got, error } if got == id => Err(io::Error::other(error)),
                _ => Err(io::Error::other("vegad reply id mismatch")),
            };
        }
    }

    pub fn event(&mut self) -> io::Result<Event> {
        if let Some(event) = self.events.pop_front() {
            return Ok(event);
        }
        Ok(serde_json::from_slice(&self.line()?)?)
    }

    fn line(&mut self) -> io::Result<Vec<u8>> {
        self.line_until(limit(self.deadline, Duration::from_secs(7)))
    }

    fn line_until(&mut self, deadline: Instant) -> io::Result<Vec<u8>> {
        let mut line = Vec::new();
        loop {
            let timeout = self
                .stream
                .get_ref()
                .set_read_timeout(Some(remaining(deadline)?));
            // Darwin rejects SO_RCVTIMEO on a disconnected Unix socket, even
            // with a complete reply still queued. Read it before reporting EOF.
            // A disconnected socket cannot block, so the old timeout is safe.
            match timeout {
                Err(e) if cfg!(target_os = "macos") && e.kind() == io::ErrorKind::InvalidInput => {}
                other => other?,
            }
            let buf = self.stream.fill_buf()?;
            if buf.is_empty() {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "vegad disconnected",
                ));
            }
            let end = buf.iter().position(|b| *b == b'\n');
            let n = end.map_or(buf.len(), |i| i + 1);
            if line.len() + n > MAX_LINE + 1 {
                return Err(io::Error::other("vegad reply exceeds line limit"));
            }
            line.extend_from_slice(&buf[..n]);
            self.stream.consume(n);
            if end.is_some() {
                return Ok(line);
            }
        }
    }
}

fn remaining(deadline: Instant) -> io::Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|d| !d.is_zero())
        .ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "vegad API deadline exceeded"))
}

fn limit(deadline: Option<Instant>, budget: Duration) -> Instant {
    let normal = Instant::now() + budget;
    deadline.map_or(normal, |at| at.min(normal))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_complete_frames_after_the_peer_closes() {
        let (stream, mut peer) = UnixStream::pair().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(7)))
            .unwrap();
        let mut client = Client {
            stream: BufReader::new(stream),
            next_id: 0,
            events: Default::default(),
            deadline: None,
        };
        peer.write_all(b"first\nsecond\n").unwrap();
        drop(peer);
        assert_eq!(client.line().unwrap(), b"first\n");
        assert_eq!(client.line().unwrap(), b"second\n");
        assert_eq!(
            client.line().unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
    }
}
