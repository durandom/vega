//! The framed hc connect transport for one local terminal. Wire layout:
//! herdr-core v0.1.23 crates/herdr-core/src/wire.rs and attach.rs.
use super::{bad, terminal, Failure};
use crate::hc::{decode, request, transport_error};
use crate::mux::attachment::{Channel, Output, Pending, Update, View};
use serde_json::{json, Value};
use std::{collections::VecDeque, process::Stdio};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

const DATA: u8 = 0;
const CREDIT: u8 = 1;
const CLOSE: u8 = 2;
const RESIZE: u8 = 3;
const HEADER: usize = 9;
const WINDOW: usize = 256 * 1024;
const MAX_CONTROL: usize = 1024 * 1024;

struct Frame {
    channel: u32,
    kind: u8,
    bytes: Vec<u8>,
}

struct Stream {
    transport: Child,
    reader: BufReader<ChildStdout>,
    writer: Option<ChildStdin>,
    partial: Vec<u8>,
    early: VecDeque<Frame>,
    channel: u32,
    observe: bool,
}

fn reply(method: &str, bytes: Vec<u8>) -> Result<Value, Failure> {
    decode(
        method,
        crate::RpcLine {
            line: Ok(bytes),
            stderr: vec![],
        },
    )
}

fn rpc(method: &str, params: Value) -> Result<Vec<u8>, Failure> {
    crate::hc_schema::params(method, &params).map_err(bad)?;
    Ok(request(method, params))
}

pub(super) async fn open(view: View) -> Result<Box<dyn Channel>, Failure> {
    let params = json!({
        "terminal":view.terminal.id, "cols":view.cols, "rows":view.rows,
        "observe":view.observe, "history":0, "resize_notifications":true,
        "caller":view.caller.as_ref().map(|t| &t.id)
    });
    let connect = rpc("hello", json!({"framed":true}))?;
    let attach = rpc("terminal.attach", params)?;
    let mut child = Command::new("hc")
        .arg("connect")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(transport_error)?;
    let mut stream = Stream {
        reader: BufReader::new(child.stdout.take().expect("piped")),
        writer: child.stdin.take(),
        transport: child,
        early: VecDeque::new(),
        partial: vec![],
        channel: 0,
        observe: view.observe,
    };
    stream
        .writer
        .as_mut()
        .expect("piped")
        .write_all(&connect)
        .await
        .map_err(transport_error)?;
    let mut line = Vec::new();
    (&mut stream.reader)
        .take(MAX_CONTROL as u64 + 1)
        .read_until(b'\n', &mut line)
        .await
        .map_err(transport_error)?;
    if line.len() > MAX_CONTROL || !line.ends_with(b"\n") || reply("hello", line)?["framed"] != true
    {
        return Err(bad("hc did not negotiate framed I/O"));
    }
    stream.write(DATA, &attach).await?;
    // The paint may precede the attach reply. Queue at most one uncredited
    // window, and cap frame count independently for empty control messages.
    let mut queued = 0;
    loop {
        let f = stream.frame().await?;
        if f.channel == 0 {
            if f.kind != DATA {
                return Err(bad("invalid hc attach control frame"));
            }
            let result = reply("terminal.attach", f.bytes)?;
            stream.channel = result["channel"]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .filter(|n| *n != 0)
                .ok_or_else(|| bad("invalid hc attach channel"))?;
            if terminal(&result["terminal"])?.id != view.terminal {
                return Err(bad("hc attached a different terminal"));
            }
            return Ok(Box::new(stream));
        }
        queued += f.bytes.len();
        if queued > WINDOW || stream.early.len() >= 256 {
            return Err(bad("hc exceeded the initial attach window"));
        }
        stream.early.push_back(f);
    }
}

impl Stream {
    async fn write(&mut self, kind: u8, payload: &[u8]) -> Result<(), Failure> {
        let mut frame = Vec::with_capacity(HEADER + payload.len());
        frame.extend(self.channel.to_le_bytes());
        frame.push(kind);
        frame.extend((payload.len() as u32).to_le_bytes());
        frame.extend(payload);
        self.writer
            .as_mut()
            .ok_or_else(|| bad("detached terminal"))?
            .write_all(&frame)
            .await
            .map_err(transport_error)
    }

    async fn fill(&mut self, need: usize) -> Result<(), Failure> {
        // Keep partial bytes on the channel across cancelled next() calls.
        while self.partial.len() < need {
            let buffer = self.reader.fill_buf().await.map_err(transport_error)?;
            if buffer.is_empty() {
                return Err(bad("hc attach stream ended without a close frame"));
            }
            let n = buffer.len().min(need - self.partial.len());
            self.partial.extend_from_slice(&buffer[..n]);
            self.reader.consume(n);
        }
        Ok(())
    }

    async fn frame(&mut self) -> Result<Frame, Failure> {
        self.fill(HEADER).await?;
        let channel = u32::from_le_bytes(self.partial[..4].try_into().unwrap());
        let kind = self.partial[4];
        let size = u32::from_le_bytes(self.partial[5..HEADER].try_into().unwrap()) as usize;
        if size > if channel == 0 { MAX_CONTROL } else { WINDOW } {
            return Err(bad("oversized hc attach frame"));
        }
        self.fill(HEADER + size).await?;
        let bytes = self.partial.split_off(HEADER);
        self.partial.clear();
        Ok(Frame {
            channel,
            kind,
            bytes,
        })
    }
}

impl Channel for Stream {
    fn next(&mut self) -> Pending<'_, Output> {
        Box::pin(async move {
            let frame = match self.early.pop_front() {
                Some(f) => f,
                None => self.frame().await?,
            };
            if frame.channel != self.channel {
                return Err(bad("unexpected hc attach channel"));
            }
            match frame.kind {
                DATA if !frame.bytes.is_empty() => Ok(Output::Bytes(frame.bytes)),
                CLOSE => Ok(Output::Closed),
                RESIZE if frame.bytes.len() == 4 => {
                    let cols = u16::from_le_bytes(frame.bytes[..2].try_into().unwrap());
                    let rows = u16::from_le_bytes(frame.bytes[2..].try_into().unwrap());
                    Ok(Output::Resize(cols, rows))
                }
                _ => Err(bad("invalid hc attach frame")),
            }
        })
    }

    fn update(&mut self, update: Update) -> Pending<'_, ()> {
        Box::pin(async move {
            match update {
                Update::Consumed(n) => self.write(CREDIT, &(n as u32).to_le_bytes()).await,
                Update::Detach => {
                    self.write(CLOSE, &[]).await?;
                    // Allow connect to forward pending bytes and the close before
                    // kill_on_drop cleans up a stalled transport.
                    self.writer.take();
                    let _ = tokio::time::timeout(
                        std::time::Duration::from_millis(300),
                        self.transport.wait(),
                    )
                    .await;
                    Ok(())
                }
                Update::Input(bytes) if !self.observe => self.write(DATA, &bytes).await,
                Update::Resize(cols, rows) if !self.observe => {
                    self.write(RESIZE, &[cols.to_le_bytes(), rows.to_le_bytes()].concat())
                        .await
                }
                _ => Err(bad("an observer cannot send input or resize")),
            }
        })
    }
}
