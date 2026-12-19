//! macOS hardware event clocks. No tap, event contents or child process.
use super::Sample;

/// The same HID event set must drive both clocks. Apple documents
/// kCGAnyInputEventType for both the counter and elapsed-time queries.
#[cfg(any(test, target_os = "macos"))]
pub(super) fn hid(
    count: impl FnOnce(i32, u32) -> u32,
    elapsed: impl FnOnce(i32, u32) -> f64,
) -> Option<Sample> {
    const HID_SYSTEM_STATE: i32 = 1;
    const ANY_INPUT: u32 = u32::MAX;
    Some(Sample {
        events: count(HID_SYSTEM_STATE, ANY_INPUT),
        seconds: elapsed(HID_SYSTEM_STATE, ANY_INPUT),
        now: u64::try_from(crate::now_ms()).ok()?,
    })
}

#[cfg(target_os = "macos")]
pub(super) fn read() -> Option<Sample> {
    // CoreGraphics/CGEventTypes.h: CGEventSourceStateID is int32_t and
    // CGEventType is uint32_t. Use the HID table, not a session event tap.
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGEventSourceCounterForEventType(state: i32, event: u32) -> u32;
        fn CGEventSourceSecondsSinceLastEventType(state: i32, event: u32) -> f64;
    }
    // SAFETY: Both CoreGraphics functions take only the two documented
    // scalar enum values. The return types are uint32_t and CFTimeInterval.
    hid(
        |state, event| unsafe { CGEventSourceCounterForEventType(state, event) },
        |state, event| unsafe { CGEventSourceSecondsSinceLastEventType(state, event) },
    )
}

// Linux IdleSinceHint is an idle transition, not an input timestamp.
#[cfg(not(target_os = "macos"))]
pub(super) fn read() -> Option<Sample> {
    None
}
