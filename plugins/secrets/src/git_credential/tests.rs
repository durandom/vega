use super::*;
use jsonwebtoken::{decode, DecodingKey, Validation};
use rsa::pkcs1::EncodeRsaPrivateKey;
use rsa::pkcs8::{EncodePublicKey, LineEnding};
use serde_json::Value;
use std::net::TcpListener;
use std::sync::OnceLock;

/// Disposable RSA material exists only in this test process, never in the repo.
fn fake_key() -> &'static (Secret, String) {
    static KEY: OnceLock<(Secret, String)> = OnceLock::new();
    KEY.get_or_init(|| {
        let key = rsa::RsaPrivateKey::new(&mut rand::rngs::OsRng, 2048).unwrap();
        let pem = key.to_pkcs1_pem(LineEnding::LF).unwrap();
        let public = key
            .to_public_key()
            .to_public_key_pem(LineEnding::LF)
            .unwrap();
        (Secret::new(pem.to_string()), public)
    })
}

fn policy() -> Policy {
    serde_json::from_value(json!({
        "callers": {"triton": ["durandom/vega"], "rhea": ["b4mad-technologies/orrery"]},
        "apps": {
            "durandom": {"installation": 111, "secret": "durandom-app"},
            "b4mad-technologies": {"installation": 222, "secret": "b4mad-app"}
        }
    }))
    .unwrap()
}

/// Bind loopback only; inspect the real HTTP request and JWT before responding.
fn api(status: u16, body: Value) -> (String, thread::JoinHandle<(String, Value, Value)>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let thread = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut bytes = Vec::new();
        let mut byte = [0];
        while !bytes.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte).unwrap();
            bytes.push(byte[0]);
        }
        let headers = String::from_utf8(bytes).unwrap();
        let value = |name: &str| {
            headers
                .lines()
                .find_map(|line| {
                    let (key, value) = line.split_once(':')?;
                    key.eq_ignore_ascii_case(name)
                        .then(|| value.trim().to_owned())
                })
                .unwrap()
        };
        let mut bytes = vec![0; value("content-length").parse::<usize>().unwrap()];
        stream.read_exact(&mut bytes).unwrap();
        let body_request = serde_json::from_slice(&bytes).unwrap();
        let auth = value("authorization");
        let token = auth.strip_prefix("Bearer ").unwrap();
        let key = DecodingKey::from_rsa_pem(fake_key().1.as_bytes()).unwrap();
        let claims = decode::<Value>(token, &key, &Validation::new(Algorithm::RS256))
            .unwrap()
            .claims;
        let response = body.to_string();
        write!(stream, "HTTP/1.1 {status} Fake\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}", response.len()).unwrap();
        (
            headers.lines().next().unwrap().to_owned(),
            body_request,
            claims,
        )
    });
    (address, thread)
}

fn response(token: &str, seconds: i64) -> Value {
    json!({"token": token, "expires_at": (OffsetDateTime::now_utc() + time::Duration::seconds(seconds)).format(&Rfc3339).unwrap()})
}

#[test]
fn mint_verifies_signature_scope_and_owner_selected_apps() {
    for (caller, repo, installation, id, secret) in [
        ("triton", "durandom/vega", 111, "6284061", "durandom-app"),
        (
            "rhea",
            "b4mad-technologies/orrery",
            222,
            "6284085",
            "b4mad-app",
        ),
    ] {
        let (url, server) = api(201, response("fake_installation_token", 3590));
        let output = serve(
            caller,
            Some(REMOTE_COMMAND),
            &request(repo),
            &policy(),
            |name| {
                assert_eq!(name, secret);
                Ok(Secret::new(fake_key().0.expose().to_owned()))
            },
            &url,
        )
        .unwrap();
        let frame = fields(output.expose()).unwrap();
        assert_eq!(frame["password"], "fake_installation_token");
        validate_response(output).unwrap();
        let (path, body, claims) = server.join().unwrap();
        assert_eq!(
            path,
            format!("POST /app/installations/{installation}/access_tokens HTTP/1.1")
        );
        assert_eq!(
            body,
            json!({"repositories": [repo.split_once('/').unwrap().1], "permissions": {"contents":"write"}})
        );
        assert_eq!(claims["iss"], id);
        assert_eq!(
            claims["exp"].as_i64().unwrap() - claims["iat"].as_i64().unwrap(),
            600
        );
    }
}

#[test]
fn forced_command_and_caller_scope_reject_before_loading_key() {
    for (caller, original, input) in [
        ("triton", None, request("durandom/vega")),
        ("triton", Some("sh -c whoami"), request("durandom/vega")),
        (
            "triton",
            Some("vega secrets git-credential serve --caller rhea"),
            request("durandom/vega"),
        ),
        ("unknown", Some(REMOTE_COMMAND), request("durandom/vega")),
        (
            "triton",
            Some(REMOTE_COMMAND),
            request("b4mad-technologies/orrery"),
        ),
        ("triton", Some(REMOTE_COMMAND), request("durandom/other")),
        (
            "triton",
            Some(REMOTE_COMMAND),
            "caller=rhea\nprotocol=https\nhost=github.com\npath=b4mad-technologies/orrery\n\n"
                .to_owned(),
        ),
        ("triton", Some(REMOTE_COMMAND), "exec=sh\n\n".to_owned()),
    ] {
        assert!(serve(
            caller,
            original,
            &input,
            &policy(),
            |_| panic!("key lookup on denied request"),
            "http://127.0.0.1:1"
        )
        .is_err());
    }
}

#[test]
fn exact_protocol_only_and_canonical_git_suffix() {
    assert_eq!(
        repository(&request("Durandom/Vega.git")).unwrap(),
        "durandom/vega"
    );
    assert_eq!(
        repository("protocol=https\nhost=github.com\npath=durandom/vega\n").unwrap(),
        "durandom/vega"
    );
    for input in [
        "protocol=http\nhost=github.com\npath=durandom/vega\n\n",
        "protocol=https\nhost=github.com.evil\npath=durandom/vega\n\n",
        "protocol=https\nhost=github.com:443\npath=durandom/vega\n\n",
        "protocol=https\nhost=github.com\n\n",
        "protocol=https\nhost=github.com\npath=durandom/vega/extra\n\n",
        "protocol=https\nhost=github.com\npath=durandom/../vega\n\n",
        "protocol=https\nhost=github.com\npath=durandom/%76ega\n\n",
        "protocol=https\nhost=github.com\npath=durandom/vega\npath=durandom/other\n\n",
        "protocol=https\nhost=github.com\npath=durandom/vega\n\nexec=sh\n\n",
        "protocol=https\r\nhost=github.com\r\npath=durandom/vega\r\n\r\n",
    ] {
        assert!(repository(input).is_err(), "accepted malformed protocol");
    }
    assert!(app_id("attacker").is_err());
    assert!(bounded(vec![b'x'; LIMIT as usize + 1].as_slice()).is_err());
    assert!(fields("protocol=https\0\n\n").is_err());
}

#[test]
fn expiry_response_injection_and_api_failures_redact_values() {
    for (status, body, expected) in [
        (
            401,
            json!({"message":"fake_secret_do_not_echo"}),
            "credential_api",
        ),
        (
            403,
            json!({"token":"fake_secret_do_not_echo"}),
            "credential_api",
        ),
        (
            429,
            json!({"message":"fake_secret_do_not_echo"}),
            "credential_api",
        ),
        (
            302,
            json!({"message":"fake_secret_do_not_echo"}),
            "credential_api",
        ),
        (
            201,
            response("fake_secret_do_not_echo", -1),
            "credential_expiry",
        ),
        (
            201,
            response("fake_secret_do_not_echo", 7200),
            "credential_expiry",
        ),
        (
            201,
            response("fake\npassword=injection", 3590),
            "credential_response",
        ),
        (
            201,
            json!({"token":"fake_secret_do_not_echo"}),
            "credential_response",
        ),
    ] {
        let (url, server) = api(status, body);
        let error = serve(
            "triton",
            Some(REMOTE_COMMAND),
            &request("durandom/vega"),
            &policy(),
            |_| Ok(Secret::new(fake_key().0.expose().to_owned())),
            &url,
        )
        .unwrap_err();
        assert_eq!(error.code, expected);
        assert!(!format!("{error:?}").contains("fake_secret"));
        server.join().unwrap();
    }
    assert!(credential("fake", now().unwrap() + 10, now().unwrap()).is_err());
    assert!(validate_response(Secret::new(
        "username=x-access-token\npassword=fake\n\n".into()
    ))
    .is_err());
    assert_eq!(
        jwt(
            6284061,
            &Secret::new("fake_secret_do_not_echo".into()),
            now().unwrap()
        )
        .unwrap_err()
        .code,
        "credential_signing"
    );
}

#[test]
fn key_failures_are_redacted() {
    let error = serve(
        "triton",
        Some(REMOTE_COMMAND),
        &request("durandom/vega"),
        &policy(),
        |_| {
            Err(Error::new(
                "fake",
                "fake_secret_do_not_echo",
                "fake_secret_do_not_echo",
            ))
        },
        "http://127.0.0.1:1",
    )
    .unwrap_err();
    assert_eq!(error.code, "credential_key");
    assert!(!error.to_string().contains("fake_secret"));
}

#[cfg(unix)]
fn shell(script: &str) -> Command {
    let mut command = Command::new("sh");
    command.args(["-c", script]);
    command
}

#[test]
#[cfg(unix)]
fn transport_private_protocol_and_failure_handling() {
    let expiry = now().unwrap() + 3590;
    let script = format!("read first; test \"$first\" = protocol=https || exit 1; printf 'username=x-access-token\\npassword=fake_token\\npassword_expiry_utc={expiry}\\n\\n'");
    let (retry, output) = exchange(
        shell(&script),
        &request("durandom/vega"),
        Duration::from_secs(1),
    )
    .unwrap();
    assert!(!retry);
    assert!(output.expose().contains("password=fake_token"));
    let (retry, output) = exchange(
        shell("printf 'Permission denied (publickey)\\n' >&2; exit 255"),
        "",
        Duration::from_secs(1),
    )
    .unwrap();
    assert!(retry);
    assert!(output.expose().is_empty());
    for script in [
        "printf fake_secret_do_not_echo; exit 1",
        "printf 'password=fake_secret_do_not_echo\\n\\n'",
        "printf '%05000d' 0",
    ] {
        let error = exchange(shell(script), "", Duration::from_secs(1)).unwrap_err();
        assert!(!error.to_string().contains("fake_secret"));
    }
    let start = Instant::now();
    let error = exchange(shell("exec sleep 5"), "", Duration::from_millis(50)).unwrap_err();
    assert_eq!(error.code, "credential_transport_timeout");
    assert!(start.elapsed() < Duration::from_secs(2));
}

#[test]
fn ssh_uses_batch_verified_private_transport() {
    let command = ssh("ganymede");
    let args: Vec<_> = command.get_args().map(|a| a.to_str().unwrap()).collect();
    assert!(args.contains(&"BatchMode=yes"));
    assert!(args.contains(&"StrictHostKeyChecking=yes"));
    assert!(args.contains(&"ForwardAgent=no"));
    assert_eq!(&args[args.len() - 2..], &["ganymede", REMOTE_COMMAND]);
}

#[test]
fn git_metadata_is_ignored_only_before_the_admin_boundary() {
    let input = format!("capability[]=authtype\ncapability[]=state\nwwwauth[]=Basic realm=GitHub\nwwwauth[]=Bearer\n{}", request("durandom/vega"));
    assert_eq!(git_repository(&input).unwrap(), "durandom/vega");
    assert!(repository(&input).is_err());
    assert_eq!(
        request(&git_repository(&input).unwrap()),
        request("durandom/vega")
    );
    assert!(git_repository(&format!("caller=rhea\n{input}")).is_err());
    assert!(git_repository(&format!("{input}capability[]=state\n\n")).is_err());
}

#[test]
fn expiry_tolerates_small_clock_skew_without_accepting_long_lived_tokens() {
    let now = 1000;
    assert!(check_expiry(now + 31, now).is_ok());
    assert!(check_expiry(now + 30, now).is_err());
    assert!(check_expiry(now + 3600, now).is_ok());
    assert!(check_expiry(now + 3601, now).is_ok());
    assert!(check_expiry(now + 3720, now).is_ok());
    assert!(check_expiry(now + 3721, now).is_err());
    assert!(check_expiry(now + 7200, now).is_err());
}
