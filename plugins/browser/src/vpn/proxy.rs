//! Chromium's profile proxy preference survives app-shim launches. Unlike a
//! macOS managed policy it is scoped to this user-data-dir, not every Helium.
use super::*;
use std::io::Write;

impl Vpn {
    fn proxy_preferences(&self) -> Result<(PathBuf, serde_json::Value), Failure> {
        let path = self.profile.join("Default/Preferences");
        for p in path
            .ancestors()
            .take_while(|p| p.starts_with(&self.profile))
        {
            if fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink()) {
                return Err(fail("VPN preferences path must not contain symlinks"));
            }
        }
        let value = match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|_| fail("invalid VPN Preferences; refusing to overwrite"))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => serde_json::json!({}),
            Err(e) => return Err(fail(format!("read VPN Preferences: {e}"))),
        };
        if !value.is_object() {
            return Err(fail(
                "VPN Preferences must be an object; refusing to overwrite",
            ));
        }
        Ok((path, value))
    }

    fn proxy_preference(&self) -> serde_json::Value {
        serde_json::json!({"mode":"fixed_servers",
            "server":format!("socks5://127.0.0.1:{}", self.socks),
            "bypass_list":"<-loopback>"})
    }

    pub(super) fn proxy_persisted(&self) -> Result<bool, Failure> {
        let (_, prefs) = self.proxy_preferences()?;
        Ok(prefs["proxy"] == self.proxy_preference())
    }

    pub(super) fn persist_proxy(&self) -> Result<(), Failure> {
        let (path, mut prefs) = self.proxy_preferences()?;
        if prefs["proxy"] == self.proxy_preference() {
            return Ok(());
        }
        if !procs::with_profile(&procs::scan(), &self.profile.display().to_string()).is_empty() {
            return Err(fail("quit the VPN browser before persisting its proxy; run vega browser vpn start afterwards"));
        }
        prefs["proxy"] = self.proxy_preference();
        let dir = path.parent().expect("Default directory");
        fs::create_dir_all(dir).map_err(|e| fail(e.to_string()))?;
        let mut file = tempfile::NamedTempFile::new_in(dir).map_err(|e| fail(e.to_string()))?;
        serde_json::to_writer(&mut file, &prefs).map_err(|e| fail(e.to_string()))?;
        file.flush().map_err(|e| fail(e.to_string()))?;
        file.persist(path).map_err(|e| fail(e.to_string()))?;
        Ok(())
    }
}
