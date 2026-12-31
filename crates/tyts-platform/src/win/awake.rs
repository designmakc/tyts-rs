//! A request to the system's power manager.

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Power::{
    PowerClearRequest, PowerCreateRequest, PowerRequestSystemRequired, PowerSetRequest,
};
use windows::Win32::System::SystemServices::POWER_REQUEST_CONTEXT_VERSION;
use windows::Win32::System::Threading::{
    POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0,
};
use windows::core::{PWSTR, w};

pub struct Awake(HANDLE);

impl Awake {
    pub fn keep() -> Option<Awake> {
        let why = REASON_CONTEXT {
            Version: POWER_REQUEST_CONTEXT_VERSION,
            Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
            Reason: REASON_CONTEXT_0 {
                // The system only reads it.
                SimpleReasonString: PWSTR(w!("Recording a call").as_ptr().cast_mut()),
            },
        };
        // SAFETY: the reason is whole and lives through the call; the handle is ours from here on.
        let kept = Awake(unsafe { PowerCreateRequest(&raw const why) }.ok()?);
        // SAFETY: the handle is of a request.
        unsafe { PowerSetRequest(kept.0, PowerRequestSystemRequired) }.ok()?;
        Some(kept)
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        // SAFETY: the handle is ours and is closed once. There is nothing to clear when it was
        // not set: that is an error without harm.
        unsafe {
            let _ = PowerClearRequest(self.0, PowerRequestSystemRequired);
            let _ = CloseHandle(self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_request_is_made_and_taken_back() {
        let kept = Awake::keep().expect("the system refused");
        // SAFETY: the handle is of a request. It fails when nothing was set.
        unsafe { PowerClearRequest(kept.0, PowerRequestSystemRequired) }.unwrap();
        drop(kept);
        assert!(Awake::keep().is_some());
    }
}
