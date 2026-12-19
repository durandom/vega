//! Dedicated live terminal connection. A failed operation is never retried.
use super::{Client, Event};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::io;
use std::time::Duration;

pub const MAX_BYTES: usize = 16 * 1024;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Attach {
    pub terminal: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caller: Option<String>,
    pub cols: u16,
    pub rows: u16,
    pub observe: bool,
}

pub fn valid_size(cols: u16, rows: u16) -> bool {
    cols > 0 && rows > 0 && u32::from(cols) * u32::from(rows) <= 1_000_000
}

#[derive(Debug, PartialEq)]
pub enum Output {
    Bytes(Vec<u8>),
    Resize(u16, u16),
    Closed(String),
}

pub struct Attachment {
    client: Client,
    sub: u64,
    observe: bool,
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid terminal stream")
}

impl Client {
    /// Use a fresh connection. Only one terminal can own its event stream.
    pub fn attach(mut self, view: Attach) -> io::Result<Attachment> {
        if !self.hello().methods.iter().any(|m| m == "terminal.attach") {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "vegad does not advertise terminal.attach",
            ));
        }
        let result = self.call("terminal.attach", serde_json::to_value(&view)?)?;
        let sub = result["sub"].as_u64().ok_or_else(invalid)?;
        if result["observe"] != view.observe {
            return Err(invalid());
        }
        Ok(Attachment {
            client: self,
            sub,
            observe: view.observe,
        })
    }
}

impl Attachment {
    /// A timeout returns None. EOF or a malformed event ends the attachment.
    pub fn receive(&mut self, timeout: Duration) -> io::Result<Option<Output>> {
        if !self.client.wait_event(timeout)? {
            return Ok(None);
        }
        let Event { event, sub, data } = self.client.event()?;
        if sub != self.sub {
            return Err(invalid());
        }
        Ok(Some(match event.as_str() {
            "terminal.output" => {
                let bytes = STANDARD
                    .decode(data["bytes"].as_str().ok_or_else(invalid)?)
                    .map_err(|_| invalid())?;
                if bytes.is_empty() || bytes.len() > MAX_BYTES {
                    return Err(invalid());
                }
                Output::Bytes(bytes)
            }
            "terminal.resized" => {
                let cols = serde_json::from_value(data["cols"].clone())?;
                let rows = serde_json::from_value(data["rows"].clone())?;
                if !valid_size(cols, rows) {
                    return Err(invalid());
                }
                Output::Resize(cols, rows)
            }
            "terminal.closed" => {
                Output::Closed(data["reason"].as_str().ok_or_else(invalid)?.into())
            }
            _ => return Err(invalid()),
        }))
    }

    fn interactive(&self) -> io::Result<()> {
        if self.observe {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "this attachment is read-only",
            ));
        }
        Ok(())
    }

    pub fn input(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.interactive()?;
        for chunk in bytes.chunks(MAX_BYTES) {
            self.client
                .call("terminal.input", json!({"bytes": STANDARD.encode(chunk)}))?;
        }
        Ok(())
    }

    pub fn resize(&mut self, cols: u16, rows: u16) -> io::Result<()> {
        self.interactive()?;
        self.client
            .call("terminal.resize", json!({"cols":cols,"rows":rows}))?;
        Ok(())
    }

    pub fn detach(mut self) -> io::Result<()> {
        self.client.call("terminal.detach", json!({}))?;
        Ok(())
    }
}
