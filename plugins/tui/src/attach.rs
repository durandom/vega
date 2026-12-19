//! Byte-preserving terminal viewer. All attachment state belongs to this socket.
use crossterm::terminal::size;
use std::io::{self, IsTerminal, Read, Write};
use std::time::Duration;
use vega_api::terminal::{Attach, Output, MAX_BYTES};

const DETACH: u8 = 0x1d; // Ctrl+]

struct Restore;
impl Drop for Restore {
    fn drop(&mut self) {
        use crossterm::{
            cursor::Show,
            event::{DisableBracketedPaste, DisableFocusChange, DisableMouseCapture},
            style::{Attribute, SetAttribute},
        };
        // A live program can enable synchronized output, application
        // cursors or an enhanced keyboard protocol in the outer terminal.
        let _ = io::stdout().write_all(b"\x1b[?2026l\x1b[?1l\x1b[?7h\x1b[=0u\x1b[>4;0m");
        let _ = crossterm::execute!(
            io::stdout(),
            Show,
            SetAttribute(Attribute::Reset),
            DisableMouseCapture,
            DisableBracketedPaste,
            DisableFocusChange
        );
        ratatui::restore();
    }
}

/// Number of ordinary bytes to send before Ctrl+] or an incomplete
/// escape. Kitty CSI-u and xterm modifyOtherKeys can encode the same key
/// without emitting the control byte. Leave all other input untouched.
fn prefix(bytes: &[u8]) -> (usize, bool) {
    for (index, &b) in bytes.iter().enumerate() {
        if b == DETACH {
            return (index, true);
        }
        if b != 27 {
            continue;
        }
        let rest = &bytes[index + 1..];
        if rest.is_empty() {
            return (index, false);
        }
        let Some(params) = rest.strip_prefix(b"[") else {
            continue;
        };
        let n = params
            .iter()
            .take(64)
            .take_while(|c| c.is_ascii_digit() || matches!(**c, b';' | b':'))
            .count();
        let Some(final_byte) = params.get(n) else {
            return (index, false);
        };
        let body = std::str::from_utf8(&params[..n]).expect("ASCII parameters");
        let mut fields = body.split(';');
        let Some(key) = fields.next() else { continue };
        let Some(modifiers) = fields.next() else {
            continue;
        };
        let (mods, action) = modifiers.split_once(':').unwrap_or((modifiers, "1"));
        // Ctrl only, with optional Caps Lock and Num Lock bits.
        if !matches!(mods, "5" | "69" | "133" | "197") || !matches!(action, "1" | "2") {
            continue;
        }
        if (*final_byte == b'u' && key.split(':').next() == Some("93"))
            || (*final_byte == b'~' && key == "27" && fields.next() == Some("93"))
        {
            return (index, true);
        }
    }
    (bytes.len(), false)
}

fn readable(timeout: libc::c_int) -> io::Result<bool> {
    let mut fd = libc::pollfd {
        fd: libc::STDIN_FILENO,
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: fd is one initialized pollfd, writable for the duration of poll.
    if unsafe { libc::poll(&mut fd, 1, timeout) } < 0 {
        let e = io::Error::last_os_error();
        if e.kind() == io::ErrorKind::Interrupted {
            return Ok(false);
        }
        return Err(e);
    }
    Ok(fd.revents != 0)
}

pub fn run(terminal: &str, observe: bool) -> io::Result<()> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(io::Error::other(
            "interactive stdin and stdout are required",
        ));
    }
    let client = vega_api::Client::connect(&vega_api::endpoint()?)?;
    let mut dimensions = size()?;
    let caller = std::env::var("HC_TERMINAL_ID")
        .ok()
        .filter(|s| !s.is_empty());
    let mut viewer = client.attach(Attach {
        terminal: terminal.into(),
        caller,
        cols: dimensions.0,
        rows: dimensions.1,
        observe,
    })?;
    let _restore = Restore;
    let _terminal = ratatui::try_init()?;
    let mut buf = [0; MAX_BYTES];
    let mut pending = Vec::new();
    let mut input = io::stdin().lock();
    let mut out = io::stdout().lock();
    loop {
        if let Some(frame) = viewer.receive(Duration::from_millis(12))? {
            match frame {
                Output::Bytes(bytes) => {
                    out.write_all(&bytes)?;
                    out.flush()?;
                }
                // An observer cannot impose its size on another viewer.
                Output::Resize(..) => (),
                Output::Closed(reason) if reason == "closed" => return Ok(()),
                Output::Closed(_) => return Err(io::Error::other("terminal stream disconnected")),
            }
        }
        let current = size()?;
        if !observe && dimensions != current && current.0 > 0 && current.1 > 0 {
            viewer.resize(current.0, current.1)?;
            dimensions = current;
        }
        // Permit a split key sequence without swallowing a lone Escape.
        if readable(if pending.is_empty() { 0 } else { 15 })? {
            let count = input.read(&mut buf)?;
            if count == 0 {
                return viewer.detach();
            }
            pending.extend_from_slice(&buf[..count]);
            let (n, detach) = prefix(&pending);
            if !observe && n > 0 {
                viewer.input(&pending[..n])?;
            }
            if detach {
                return viewer.detach();
            }
            pending.drain(..n);
        } else if !pending.is_empty() {
            if !observe {
                viewer.input(&pending)?;
            }
            pending.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn detach_key_survives_split_enhanced_sequences() {
        for chord in [
            b"\x1d".as_slice(),
            b"\x1b[93;5u",
            b"\x1b[93:125;69:2u",
            b"\x1b[27;5;93~",
        ] {
            for n in 1..chord.len() {
                assert_eq!(prefix(&chord[..n]), (0, false));
            }
            assert_eq!(
                prefix(&[b"x".as_slice(), chord, b"unused"].concat()),
                (1, true)
            );
        }
        let other = b"\x1b[A\x1b[93;5:3u\x1b[27;3;93~\xff";
        assert_eq!(prefix(other), (other.len(), false));
    }
}
