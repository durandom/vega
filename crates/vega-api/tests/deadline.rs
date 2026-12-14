//! Scratch peer: the caller's deadline also bounds a call after hello succeeds.
#![cfg(unix)]
use serde_json::{json, Value};
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::net::UnixListener,
    time::{Duration, Instant},
};

#[test]
fn a_negotiated_client_keeps_the_callers_total_deadline() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("peer.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let peer = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let request: Value = serde_json::from_str(&line).unwrap();
        let reply =
            json!({"id":request["id"],"result":{"version":"fixture","schema":1,"methods":[]}});
        writeln!(reader.get_mut(), "{reply}").unwrap();
        // Keep the connection alive but do not answer the next method.
        let mut bytes = vec![];
        match reader.read_to_end(&mut bytes) {
            Ok(_) => {}
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::ConnectionReset | io::ErrorKind::BrokenPipe
                ) => {}
            Err(e) => panic!("{e}"),
        }
    });
    let started = Instant::now();
    let mut client =
        vega_api::Client::connect_until(&path, started + Duration::from_secs(1)).unwrap();
    let error = client
        .call("ui.toast", json!({"title":"fixture"}))
        .unwrap_err();
    assert!(matches!(
        error.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
    ));
    assert!(started.elapsed() < Duration::from_secs(3));
    drop(client);
    peer.join().unwrap();
}
