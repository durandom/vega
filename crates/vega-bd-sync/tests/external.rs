//! Exercise real bd and Dolt without making either a workspace prerequisite.
#![cfg(unix)]

#[test]
#[ignore = "requires bd 1.3.4, Dolt 2.7.2, Python 3.9+ and OpenSSL 3"]
fn external_server() {
    let result = std::process::Command::new("python3")
        .args(["-I", "tests/external.py"])
        .status()
        .unwrap();
    assert!(result.success(), "external bd probe: {result}");
}

#[test]
#[ignore = "requires Dolt 2.7.2 and Python 3.9+"]
fn cutover_rehearsal() {
    let result = std::process::Command::new("python3")
        .args(["-I", "../../scripts/beads_rehearsal.py"])
        .status()
        .unwrap();
    assert!(result.success(), "disposable cutover rehearsal: {result}");
}
