//! The system appearance. macOS reads the global AppleInterfaceStyle
//! preference in process (an absent key means light mode). Linux:
//! GNOME's `color-scheme` when a desktop session is visible. Elsewhere, or
//! when nothing answers: `None`, which makes the host headless unless
//! theme.toml says otherwise.

#[cfg(not(target_os = "macos"))]
use std::process::{Command, Stdio};

use crate::Mode;

pub fn mode() -> Option<Mode> {
    #[cfg(target_os = "macos")]
    return Some(macos_preference());

    #[cfg(not(target_os = "macos"))]
    desktop_mode()
}

#[cfg(not(target_os = "macos"))]
fn desktop_mode() -> Option<Mode> {
    let desktop = ["WAYLAND_DISPLAY", "DISPLAY"]
        .iter()
        .any(|k| std::env::var_os(k).is_some_and(|v| !v.is_empty()));
    if !desktop {
        return None;
    }
    let out = Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "color-scheme"])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| gnome(&String::from_utf8_lossy(&out.stdout)))
}

#[cfg(target_os = "macos")]
fn macos_preference() -> Mode {
    use core_foundation::{base::TCFType, propertylist::CFPropertyList, string::CFString};
    use core_foundation_sys::preferences::{
        kCFPreferencesAnyApplication, kCFPreferencesAnyHost, kCFPreferencesCurrentUser,
        CFPreferencesCopyValue, CFPreferencesSynchronize,
    };
    let key = CFString::new("AppleInterfaceStyle");
    // SAFETY: the constants and key are valid CF strings. Synchronize refreshes
    // this process's read cache; it has no pending preference writes to flush.
    let value = unsafe {
        CFPreferencesSynchronize(
            kCFPreferencesAnyApplication,
            kCFPreferencesCurrentUser,
            kCFPreferencesAnyHost,
        );
        CFPreferencesCopyValue(
            key.as_concrete_TypeRef(),
            kCFPreferencesAnyApplication,
            kCFPreferencesCurrentUser,
            kCFPreferencesAnyHost,
        )
    };
    if value.is_null() {
        return Mode::Light;
    }
    // SAFETY: CopyValue returned a non-null owned property list. The wrapper
    // releases it; downcast checks its type before reading a string.
    let value = unsafe { CFPropertyList::wrap_under_create_rule(value) };
    let text = value.downcast::<CFString>().map(|s| s.to_string());
    macos(text.is_some(), text.as_deref().unwrap_or(""))
}

/// A present string preference equal to `Dark` means dark; absent or other values mean light.
pub fn macos(success: bool, stdout: &str) -> Mode {
    if success && stdout.trim() == "Dark" {
        Mode::Dark
    } else {
        Mode::Light
    }
}

/// `'prefer-dark'` is dark; `'default'` and `'prefer-light'` are light.
pub fn gnome(stdout: &str) -> Mode {
    if stdout.contains("prefer-dark") {
        Mode::Dark
    } else {
        Mode::Light
    }
}

/// Headless: theme.toml decides; else a host without a readable appearance.
pub fn headless(pref: Option<bool>, os: Option<Mode>) -> bool {
    pref.unwrap_or(os.is_none())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_sampling_does_not_spawn_defaults() {
        const FIXTURE: &str = "VEGA_OS_NO_SPAWN_FIXTURE";
        if let Some(dir) = std::env::var_os(FIXTURE) {
            for _ in 0..20 {
                assert!(mode().is_some());
            }
            assert!(!std::path::Path::new(&dir).join("called").exists());
            return;
        }
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("defaults");
        std::fs::write(
            &bin,
            "#!/bin/sh\ntouch \"$VEGA_OS_NO_SPAWN_FIXTURE/called\"\necho Dark\n",
        )
        .unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "os::tests::macos_sampling_does_not_spawn_defaults",
                "--nocapture",
            ])
            .env(FIXTURE, dir.path())
            .env("PATH", format!("{}:/usr/bin:/bin", dir.path().display()))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn parses_os_answers() {
        assert_eq!(macos(true, "Dark\n"), Mode::Dark);
        assert_eq!(macos(false, ""), Mode::Light);
        assert_eq!(gnome("'prefer-dark'\n"), Mode::Dark);
        assert_eq!(gnome("'default'\n"), Mode::Light);
        assert!(headless(None, None));
        assert!(!headless(None, Some(Mode::Dark)));
        assert!(headless(Some(true), Some(Mode::Dark)));
    }
}
