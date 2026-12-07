//! Dedicated VPN profile; Chromium mechanics remain in the shared launcher.
use super::*;
mod proxy;
pub(super) mod supervisor;
mod trust;
use std::fs::{File, OpenOptions};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;

pub(super) struct Vpn {
    host: String,
    socks: u16,
    port: u16,
    profile: PathBuf,
    state: PathBuf,
    ca_sha256: String,
    /// Config `chromium`: a VPN-only browser binary (e.g. Helium), before CDP_CHROMIUM.
    chromium: Option<PathBuf>,
}

fn fail(message: impl Into<String>) -> Failure {
    Failure::new(
        "vpn",
        message,
        "vega browser vpn status; see vega browser vpn --help",
    )
}

impl Vpn {
    fn load(active: bool) -> Result<Self, Failure> {
        let home = PathBuf::from(env::var_os("HOME").unwrap_or_default());
        let state = resolved(
            &env::var_os("XDG_STATE_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".local/state"))
                .join("vega/browser/vpn"),
        )?;
        let config = env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"))
            .join("vega/browser-vpn.json");
        let config = if active && state.join("active.json").is_file() {
            state.join("active.json")
        } else {
            config
        };
        let value: serde_json::Value = match fs::read_to_string(config) {
            Ok(s) => {
                serde_json::from_str(&s).map_err(|e| fail(format!("invalid VPN config: {e}")))?
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => serde_json::json!({}),
            Err(e) => return Err(fail(e.to_string())),
        };
        let obj = value
            .as_object()
            .ok_or_else(|| fail("VPN config must be an object"))?;
        for key in obj.keys() {
            if ![
                "host",
                "socks_port",
                "cdp_port",
                "profile",
                "ca_sha256",
                "chromium",
            ]
            .contains(&key.as_str())
            {
                return Err(fail(format!("unknown VPN config field: {key}")));
            }
        }
        let string = |key: &str, default: String| -> Result<String, Failure> {
            match obj.get(key) {
                None => Ok(default),
                Some(v) => v
                    .as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| fail(format!("{key} must be a string"))),
            }
        };
        let port = |key: &str, default: u16| -> Result<u16, Failure> {
            match obj.get(key) {
                None => Ok(default),
                Some(v) => v
                    .as_u64()
                    .and_then(|p| u16::try_from(p).ok())
                    .filter(|p| *p > 1024)
                    .ok_or_else(|| fail(format!("{key} must be a port above 1024"))),
            }
        };
        let mut v = Self {
            host: string("host", "puck".into())?,
            socks: port("socks_port", 1080)?,
            port: port("cdp_port", 9224)?,
            profile: PathBuf::from(string(
                "profile",
                home.join(".local/share/vega-chromium-vpn")
                    .display()
                    .to_string(),
            )?),
            state,
            ca_sha256: string("ca_sha256", trust::DEFAULT_SHA256.into())?.to_ascii_lowercase(),
            chromium: match obj.get("chromium") {
                None => None,
                Some(_) => Some(PathBuf::from(string("chromium", String::new())?)),
            },
        };
        if v.chromium.as_ref().is_some_and(|c| !c.is_absolute()) {
            return Err(fail(
                "chromium must be an absolute path to a Chromium-based browser binary",
            ));
        }
        if v.ca_sha256.len() != 64 || !v.ca_sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(fail("ca_sha256 must contain exactly 64 hexadecimal digits"));
        }
        if v.host.is_empty()
            || v.host.starts_with('-')
            || !v
                .host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.@".contains(&b))
        {
            return Err(fail("invalid SSH host alias"));
        }
        v.profile = resolved(&v.profile)?;
        v.state = resolved(&v.state)?;
        if v.state.to_string_lossy().chars().any(char::is_whitespace) {
            return Err(fail(
                "VPN state path must not contain whitespace (process ownership uses argv tokens)",
            ));
        }
        let g = global();
        if v.port == v.socks || [v.port, v.socks].iter().any(|p| *p == 9223 || *p == g.port) {
            return Err(fail(
                "VPN ports must differ from each other and the global CDP port",
            ));
        }
        // Dedicated names and no symlink components avoid aliases of existing user profiles.
        if !v.profile.is_absolute()
            || !v
                .profile
                .file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("vega-chromium-vpn"))
            || v.profile
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
            || v.profile.to_string_lossy().chars().any(char::is_whitespace)
            || v.profile.starts_with(resolved(&g.profile)?)
            || v.profile
                .starts_with(resolved(&home.join(".local/share/vega-chromium"))?)
        {
            return Err(fail(
                "profile must be an absolute, non-symlink dedicated vega-chromium-vpn* directory",
            ));
        }
        Ok(v)
    }

    pub(super) fn browser(&self) -> Chromium {
        Chromium {
            port: self.port,
            profile: self.profile.clone(),
            chromium: self
                .chromium
                .clone()
                .or_else(chromium_override)
                .unwrap_or_else(|| {
                    let home = PathBuf::from(env::var_os("HOME").unwrap_or_default());
                    vega_browser::chrome::binary(&home)
                }),
            extra_args: vec![
                format!("--proxy-server=socks5://127.0.0.1:{}", self.socks),
                "--proxy-bypass-list=<-loopback>".into(),
                "--disable-quic".into(),
                "--force-webrtc-ip-handling-policy=disable_non_proxied_udp".into(),
            ],
        }
    }

    fn socket(&self) -> PathBuf {
        self.state.join("ssh.sock")
    }

    pub(super) fn lock(&self) -> Result<File, Failure> {
        fs::create_dir_all(&self.state).map_err(|e| fail(e.to_string()))?;
        fs::set_permissions(&self.state, fs::Permissions::from_mode(0o700))
            .map_err(|e| fail(e.to_string()))?;
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.state.join("lock"))
            .map_err(|e| fail(e.to_string()))?;
        file.try_lock()
            .map_err(|_| fail("another VPN lifecycle command is running"))?;
        Ok(file)
    }

    fn supervisor(&self) -> Option<u32> {
        let pid: u32 = fs::read_to_string(self.state.join("autossh.pid"))
            .ok()?
            .trim()
            .parse()
            .ok()?;
        let socket = self.socket().display().to_string();
        procs::scan()
            .iter()
            .find(|p| {
                p.pid == pid
                    && p.cmd
                        .split_whitespace()
                        .next()
                        .is_some_and(|s| s.ends_with("autossh"))
                    && p.cmd.split_whitespace().any(|a| a == socket)
            })
            .map(|p| p.pid)
    }

    fn control(&self, op: &str) -> bool {
        Command::new("ssh")
            .args(["-S"])
            .arg(self.socket())
            .args(["-O", op, "-o", "BatchMode=yes", &self.host])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    fn browser_pids(&self) -> Vec<u32> {
        let g = self.browser();
        procs::scan()
            .into_iter()
            .filter(|p| {
                procs::ours(
                    std::slice::from_ref(p),
                    self.port,
                    &self.profile.display().to_string(),
                ) && p.cmd.split_whitespace().any(|a| a == g.extra_args[0])
            })
            .map(|p| p.pid)
            .collect()
    }

    // App shims can start the dedicated profile with no VPN/CDP switches.
    // Attribute only a main process of the configured binary, never helpers or
    // another browser/profile. ps joins argv with spaces, so strip the full exe.
    fn degraded_browsers(&self, processes: &[procs::Proc]) -> Vec<u32> {
        let browser = self.browser();
        let exe = browser.chromium.display().to_string();
        let profile = format!("--user-data-dir={}", self.profile.display());
        let port = format!("--remote-debugging-port={}", self.port);
        processes
            .iter()
            .filter(|p| {
                let Some(args) = p.cmd.strip_prefix(&exe).and_then(|s| s.strip_prefix(' ')) else {
                    return false;
                };
                let args: Vec<_> = args.split_whitespace().collect();
                args.contains(&profile.as_str())
                    && !args.iter().any(|a| a.starts_with("--type="))
                    && (!args.contains(&port.as_str())
                        || browser
                            .extra_args
                            .iter()
                            .any(|a| !args.contains(&a.as_str()))
                        || args.contains(&"--no-proxy-server"))
            })
            .map(|p| p.pid)
            .collect()
    }

    fn repair_browser(&self) -> Result<(), Failure> {
        let processes = procs::scan();
        let degraded = self.degraded_browsers(&processes);
        if degraded.is_empty() {
            return Ok(());
        }
        if !self.browser().chromium.is_file() {
            return Err(fail(
                "VPN browser binary is missing; correct chromium before restarting",
            ));
        }
        // Never stop a browser to discover afterwards that an unrelated process
        // owns the desired CDP port.
        if listening(self.port)
            && !procs::ours(&processes, self.port, &self.profile.display().to_string())
        {
            return Err(fail(
                "CDP port is occupied by an unrelated process; refusing to restart VPN browser",
            ));
        }
        eprintln!("VPN browser is missing required proxy/CDP flags; restarting only {} (PIDs {:?}). Its windows will close; profile and logins are retained. Run vega browser vpn status for details.", self.profile.display(), degraded);
        for pid in degraded {
            signal(pid)?;
        }
        for _ in 0..50 {
            if procs::with_profile(&procs::scan(), &self.profile.display().to_string()).is_empty()
                && !listening(self.port)
            {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(100));
        }
        Err(fail(
            "VPN browser has not stopped; no force kill or profile writes performed",
        ))
    }

    pub(super) fn require_running(&self) -> Result<(), Failure> {
        if self.supervisor().is_none()
            || !self.control("check")
            || !listening(self.socks)
            || !self.degraded_browsers(&procs::scan()).is_empty()
            || self.browser_pids().is_empty()
            || cdp::probe(self.port) != Probe::Cdp
        {
            return Err(fail(
                "VPN profile is not running; run vega browser vpn start",
            ));
        }
        Ok(())
    }

    fn settings(&self) -> serde_json::Value {
        let mut v = serde_json::json!({"host":self.host,"cdp_port":self.port,"socks_port":self.socks,"profile":self.profile,"ca_sha256":self.ca_sha256});
        // Only when set, so an active.json from before the field still matches.
        if let Some(c) = &self.chromium {
            v["chromium"] = serde_json::json!(c);
        }
        v
    }

    fn start(&self) -> Result<(), Failure> {
        if let Ok(saved) = fs::read_to_string(self.state.join("active.json")) {
            if serde_json::from_str::<serde_json::Value>(&saved)
                .ok()
                .as_ref()
                != Some(&self.settings())
            {
                return Err(fail(
                    "VPN configuration changed; run vpn stop before starting again",
                ));
            }
        }
        // Validate the tunnel before a recovery that closes browser windows.
        if self.supervisor().is_some() {
            if !self.control("check") || !listening(self.socks) {
                return Err(fail(
                    "VPN tunnel is not running; repair the tunnel before restarting the browser",
                ));
            }
        } else if listening(self.socks) {
            return Err(fail(
                "SOCKS port is already occupied; refusing to restart VPN browser",
            ));
        }
        self.repair_browser()?;
        if self.supervisor().is_some() {
            // The user may have quit the browser while the tunnel stayed up:
            // relaunch only the browser instead of refusing.
            if self.control("check")
                && listening(self.socks)
                && self.browser_pids().is_empty()
                && cdp::probe(self.port) == Probe::Nothing
                && procs::with_profile(&procs::scan(), &self.profile.display().to_string())
                    .is_empty()
            {
                let browser = self.browser();
                if !browser.chromium.is_file() {
                    return Err(Failure::new(
                        "missing_chromium",
                        format!("VPN browser is missing at {}", browser.chromium.display()),
                        "run vega browser install, or correct chromium in browser-vpn.json or CDP_CHROMIUM",
                    ));
                }
                self.trust()?;
                self.persist_proxy()?;
                ensure_chromium(&browser, None, false)?;
            }
            self.require_running()?;
            return self.trust();
        }
        let reuse_browser = !self.browser_pids().is_empty()
            && self.degraded_browsers(&procs::scan()).is_empty()
            && cdp::probe(self.port) == Probe::Cdp;
        for port in [self.port, self.socks] {
            if port == self.port && reuse_browser {
                continue;
            }
            TcpListener::bind(("127.0.0.1", port)).map_err(|_| {
                fail(format!(
                    "port {port} is already occupied; refusing to attach"
                ))
            })?;
        }
        if !reuse_browser
            && !procs::with_profile(&procs::scan(), &self.profile.display().to_string()).is_empty()
        {
            return Err(fail(
                "VPN profile already has a browser; stop it before starting",
            ));
        }
        let browser = self.browser();
        if !reuse_browser && !browser.chromium.is_file() {
            return Err(Failure::new(
                "missing_chromium",
                format!("VPN browser is missing at {}", browser.chromium.display()),
                "run vega browser install, or correct chromium in browser-vpn.json or CDP_CHROMIUM",
            ));
        }
        self.trust()?;
        // Chromium owns live Preferences. Recovery must not race its writer.
        if !reuse_browser {
            self.persist_proxy()?;
        }
        let _ = fs::remove_file(self.socket());
        fs::write(self.state.join("active.json"), self.settings().to_string())
            .map_err(|e| fail(e.to_string()))?;
        let mut child = supervisor::spawn()?;
        let result = (|| {
            for _ in 0..60 {
                if child.try_wait().map_err(|e| fail(e.to_string()))?.is_some() {
                    return Err(fail(
                        "autossh exited; check SSH BatchMode access and autossh installation",
                    ));
                }
                if listening(self.socks) && self.control("check") {
                    return if reuse_browser {
                        self.require_running()
                    } else {
                        ensure_chromium(&browser, None, false).map(|_| ())
                    };
                }
                thread::sleep(Duration::from_millis(200));
            }
            Err(fail("SSH SOCKS startup timed out"))
        })();
        if let Err(original) = &result {
            if let Err(cleanup) = self.stop_tunnel(false) {
                return Err(fail(format!(
                    "{}; cleanup also failed: {}",
                    original.message, cleanup.message
                )));
            }
        }
        result
    }

    fn stop(&self) -> Result<(), Failure> {
        for pid in self.browser_pids() {
            signal(pid)?;
        }
        self.stop_tunnel(true)
    }

    fn stop_tunnel(&self, wait_for_browser: bool) -> Result<(), Failure> {
        if let Some(pid) = self.supervisor() {
            signal(pid)?;
        }
        // Also terminates a surviving master if the supervisor already died.
        if self.socket().exists() {
            self.control("exit");
        }
        for _ in 0..30 {
            if self.supervisor().is_none()
                && !self.control("check")
                && (!wait_for_browser || self.browser_pids().is_empty())
            {
                let _ = fs::remove_file(self.state.join("autossh.pid"));
                let _ = fs::remove_file(self.state.join("active.json"));
                return Ok(());
            }
            thread::sleep(Duration::from_millis(100));
        }
        Err(fail("VPN processes have not stopped; state retained"))
    }

    fn status(&self) -> serde_json::Value {
        let degraded = self.degraded_browsers(&procs::scan());
        let proxy_persisted = self.proxy_persisted().ok();
        let supervisor = self.supervisor().is_some();
        let tunnel = supervisor && self.control("check") && listening(self.socks);
        let endpoint = if self.browser_pids().is_empty() {
            None
        } else {
            ureq::AgentBuilder::new()
                .try_proxy_from_env(false)
                .redirects(0)
                .timeout(Duration::from_secs(2))
                .build()
                .get(&format!("http://127.0.0.1:{}/json/version", self.port))
                .call()
                .ok()
                .filter(|r| r.status() == 200)
        };
        let browser = endpoint.is_some() && degraded.is_empty();
        let browser_version = endpoint
            .and_then(|r| r.into_json::<serde_json::Value>().ok())
            .and_then(|v| v["Browser"].as_str().map(str::to_owned));
        let corp = if tunnel {
            Command::new("curl")
                .args([
                    "--silent",
                    "--show-error",
                    // Reachability only, no data sent: the corp host uses an internal CA.
                    "--insecure",
                    "--noproxy",
                    "",
                    "--socks5-hostname",
                ])
                .arg(format!("127.0.0.1:{}", self.socks))
                .args([
                    "--connect-timeout",
                    "5",
                    "--max-time",
                    "8",
                    "--output",
                    "/dev/null",
                    "--write-out",
                    "%{http_code}",
                    "https://gitlab.cee.redhat.com",
                ])
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        } else {
            None
        };
        serde_json::json!({"profile":"vpn", "host":self.host, "cdp_port":self.port, "socks_port":self.socks,
            "ca_sha256":self.ca_sha256, "ca_trusted":self.ca_trusted().ok(),
            "degraded_browser_pids":degraded, "proxy_persisted":proxy_persisted,
            "supervisor":supervisor, "tunnel":tunnel,
            "supervisor_log":self.state.join("supervisor.log"),
            "last_supervisor_exit":supervisor::last_exit(&self.state),
            "recovery_command": if !supervisor { "vega browser vpn start" } else { "" }, "browser":browser, "browser_version":browser_version, "corp_http":corp,
            "hint": if !supervisor { "VPN supervisor is absent; past cause is unknown without an exit record. See last_supervisor_exit and supervisor_log; run vega browser vpn start (healthy VPN browser windows stay open)" } else if !tunnel { "Supervisor is running but SSH SOCKS is unavailable; see supervisor_log for SSH errors; autossh retries failed connections" } else if !degraded.is_empty() { "VPN browser is missing required proxy/CDP flags; run vega browser vpn start to restart only this VPN browser (windows close; profile/logins retained)" } else if proxy_persisted != Some(true) { "Proxy is not persisted for bare app-shim launches; quit the VPN browser, then run vega browser vpn start" } else if corp.is_none() { "Corp host unavailable; check VPN on puck (no automatic probe retries)" } else { "" }})
    }
}

fn resolved(path: &std::path::Path) -> Result<PathBuf, Failure> {
    if !path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(fail("VPN paths must be absolute without parent traversal"));
    }
    for parent in path.ancestors() {
        if parent.exists() {
            return parent
                .canonicalize()
                .map(|p| {
                    let rest = path.strip_prefix(parent).expect("ancestor");
                    if rest.as_os_str().is_empty() {
                        p
                    } else {
                        p.join(rest)
                    }
                })
                .map_err(|e| fail(e.to_string()));
        }
    }
    Err(fail("cannot resolve VPN path"))
}

fn signal(pid: u32) -> Result<(), Failure> {
    Command::new("kill")
        .arg(pid.to_string())
        .output()
        .map_err(|e| fail(e.to_string()))?
        .status
        .success()
        .then_some(())
        .ok_or_else(|| fail(format!("could not stop PID {pid}")))
}

fn listening(port: u16) -> bool {
    TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(200)).is_ok()
}

pub(super) fn select(args: &[String]) -> Result<(Option<Vpn>, Vec<String>), Failure> {
    let mut result = Vec::new();
    let mut selected = None;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        let value = if arg == "--profile" {
            Some(iter.next().map(String::as_str).unwrap_or(""))
        } else {
            arg.strip_prefix("--profile=")
        };
        if let Some(value) = value {
            if selected.is_some() || !matches!(value, "global" | "vpn") {
                return Err(Failure::new(
                    "usage",
                    "ab profile must be global or vpn (specified once)",
                    "omit --profile for the global Chromium",
                ));
            }
            selected = Some(value);
        } else {
            result.push(arg.clone());
        }
    }
    Ok((
        if selected == Some("vpn") {
            Some(Vpn::load(false)?)
        } else {
            None
        },
        result,
    ))
}

pub(super) fn command(args: &[String]) -> Result<ExitCode, Failure> {
    let (op, json) = match args {
        [op] if ["start", "stop", "status", "trust"].contains(&op.as_str()) => (op.as_str(), false),
        [op, flag]
            if ["start", "stop", "status", "trust"].contains(&op.as_str()) && flag == "--json" =>
        {
            (op.as_str(), true)
        }
        _ => {
            return Err(Failure::new(
                "usage",
                "expected vpn start|stop|status|trust [--json]",
                "vega browser vpn --help",
            ))
        }
    };
    let v = Vpn::load(!["start", "trust"].contains(&op))?;
    let _lock = v.lock()?;
    match op {
        "start" => v.start()?,
        "stop" => v.stop()?,
        "trust" => v.trust()?,
        _ => (),
    }
    let value = if op == "status" {
        v.status()
    } else {
        serde_json::json!({"profile":"vpn", "state":match op { "start" => "started", "trust" => "trusted", _ => "stopped" }})
    };
    if json {
        println!("{value}");
    } else {
        for (key, value) in value.as_object().expect("object") {
            println!(
                "{key}: {}",
                cell(
                    value
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| value.to_string())
                        .as_str()
                )
            );
        }
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn degraded_detection_is_scoped_to_main_binary_and_exact_profile() {
        let v = Vpn {
            host: "puck".into(),
            socks: 1080,
            port: 9224,
            profile: "/vpn/vega-chromium-vpn".into(),
            state: "/state".into(),
            ca_sha256: "00".repeat(32),
            chromium: Some("/Applications/Helium Browser.app/Contents/MacOS/Helium".into()),
        };
        let browser = v.browser();
        let base = format!(
            "{} --user-data-dir={}",
            browser.chromium.display(),
            v.profile.display()
        );
        let good = format!(
            "{base} --remote-debugging-port=9224 {}",
            browser.extra_args.join(" ")
        );
        for (command, expected) in [
            (format!("{base} --no-startup-window"), true),
            (good.replace("--remote-debugging-port=9224", ""), true),
            (
                good.replace(&browser.extra_args[0], "--proxy-server=direct://"),
                true,
            ),
            (format!("{good} --no-proxy-server"), true),
            (good.clone(), false),
            (format!("{base} --type=renderer"), false),
            (
                base.replace(
                    "--user-data-dir=/vpn/vega-chromium-vpn",
                    "--user-data-dir=/vpn/vega-chromium-vpn-other",
                ),
                false,
            ),
            (base.replace("MacOS/Helium", "MacOS/Helium-Other"), false),
            (format!("/bin/echo {base}"), false),
        ] {
            let p = procs::Proc {
                pid: 123,
                age: None,
                cmd: command.clone(),
            };
            assert_eq!(!v.degraded_browsers(&[p]).is_empty(), expected, "{command}");
        }
    }
}
