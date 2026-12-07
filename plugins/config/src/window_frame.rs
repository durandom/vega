//! Read-only display discovery; herdr-app owns placement after the first launch.
use std::path::Path;

pub fn seed(home: &Path) -> Result<(), String> {
    let path = home.join("window.json");
    if path.exists() {
        return Ok(());
    }
    let frame = main_display()?;
    let mut tmp = tempfile::NamedTempFile::new_in(home).map_err(|e| e.to_string())?;
    serde_json::to_writer_pretty(&mut tmp, &frame).map_err(|e| e.to_string())?;
    match tmp.persist_noclobber(path) {
        Ok(_) => Ok(()),
        Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(not(target_os = "macos"))]
fn main_display() -> Result<serde_json::Value, String> {
    Err("first-open console placement requires macOS; place the window manually and save its window.json before retrying".into())
}

#[cfg(target_os = "macos")]
fn main_display() -> Result<serde_json::Value, String> {
    use std::ffi::{c_char, c_void, CStr};
    #[repr(C)]
    struct Point {
        x: f64,
        y: f64,
    }
    #[repr(C)]
    struct Size {
        width: f64,
        height: f64,
    }
    #[repr(C)]
    struct Rect {
        origin: Point,
        size: Size,
    }
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGMainDisplayID() -> u32;
        fn CGDisplayBounds(display: u32) -> Rect;
    }
    #[link(name = "ColorSync", kind = "framework")]
    unsafe extern "C" {
        fn CGDisplayCreateUUIDFromDisplayID(display: u32) -> *const c_void;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFUUIDCreateString(allocator: *const c_void, uuid: *const c_void) -> *const c_void;
        fn CFStringGetCString(
            string: *const c_void,
            buffer: *mut c_char,
            size: isize,
            encoding: u32,
        ) -> bool;
        fn CFRelease(value: *const c_void);
    }
    // These APIs only read the main display's logical bounds and UUID. No window control.
    unsafe {
        let display = CGMainDisplayID();
        let rect = CGDisplayBounds(display);
        if rect.size.width <= 0.0 || rect.size.height <= 0.0 {
            return Err("main display has no usable bounds".into());
        }
        let uuid = CGDisplayCreateUUIDFromDisplayID(display);
        if uuid.is_null() {
            return Err("main display has no UUID".into());
        }
        let string = CFUUIDCreateString(std::ptr::null(), uuid);
        CFRelease(uuid);
        if string.is_null() {
            return Err("cannot read main display UUID".into());
        }
        let mut buffer = [0 as c_char; 128];
        let ok = CFStringGetCString(
            string,
            buffer.as_mut_ptr(),
            buffer.len() as isize,
            0x08000100,
        );
        CFRelease(string);
        if !ok {
            return Err("cannot encode main display UUID".into());
        }
        let uuid = CStr::from_ptr(buffer.as_ptr()).to_string_lossy();
        Ok(placement(
            [
                rect.origin.x,
                rect.origin.y,
                rect.size.width,
                rect.size.height,
            ],
            &uuid,
        ))
    }
}

#[cfg(any(target_os = "macos", test))]
fn placement([x, y, width, height]: [f64; 4], uuid: &str) -> serde_json::Value {
    // Match gpui Display::uuid().to_string(), which uses lowercase UUIDs.
    serde_json::json!({"state":"windowed", "bounds":[x + width * 0.1, y, width * 0.8, height / 2.0], "display":uuid.to_ascii_lowercase()})
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn frame_is_top_centered_in_logical_display_bounds_with_matching_uuid_format() {
        let frame = placement([-1920.0, 40.0, 1920.0, 1080.0], "ABCD-EF");
        assert_eq!(
            frame["bounds"],
            serde_json::json!([-1728.0, 40.0, 1536.0, 540.0])
        );
        assert_eq!(frame["display"], "abcd-ef");
        assert_eq!(frame["state"], "windowed");
    }

    #[test]
    fn existing_placement_is_never_overwritten() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("window.json");
        fs::write(&path, "user placement").unwrap();
        seed(home.path()).unwrap();
        assert_eq!(fs::read_to_string(path).unwrap(), "user placement");
    }
}
