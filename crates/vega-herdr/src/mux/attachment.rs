//! A live view of one terminal. Dropping the view detaches the viewer only.
use super::{Failure, TerminalId};
use std::future::Future;
use std::pin::Pin;

pub type Pending<'a, T> = Pin<Box<dyn Future<Output = Result<T, Failure>> + Send + 'a>>;

pub struct View {
    pub terminal: TerminalId,
    pub caller: Option<TerminalId>,
    pub cols: u16,
    pub rows: u16,
    pub observe: bool,
}

#[derive(Debug, PartialEq)]
pub enum Output {
    Bytes(Vec<u8>),
    Resize(u16, u16),
    Closed,
}

pub enum Update {
    Input(Vec<u8>),
    Resize(u16, u16),
    /// Replenish the backend's output window only after forwarding these bytes.
    Consumed(usize),
    Detach,
}

pub trait Channel: Send {
    /// Cancellation-safe. Concurrent UI input cannot discard part of a frame.
    fn next(&mut self) -> Pending<'_, Output>;
    /// A failed or interrupted write invalidates the channel. Never replay it.
    fn update(&mut self, update: Update) -> Pending<'_, ()>;
}
