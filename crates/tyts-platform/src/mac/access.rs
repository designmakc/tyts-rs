use std::cell::Cell;
use std::process::Command;

use block2::RcBlock;
use objc2::runtime::Bool;
use objc2_application_services::{
    AXIsProcessTrusted, AXIsProcessTrustedWithOptions, kAXTrustedCheckOptionPrompt,
};
use objc2_av_foundation::{AVAuthorizationStatus, AVCaptureDevice, AVMediaTypeAudio};
use objc2_core_foundation::{CFBoolean, CFDictionary};
use objc2_core_graphics::{
    CGPreflightListenEventAccess, CGPreflightScreenCaptureAccess, CGRequestListenEventAccess,
    CGRequestScreenCaptureAccess,
};

use crate::{Access, Permission};

pub fn access(p: Permission) -> Access {
    let allowed = match p {
        // Without Input Monitoring the tap may hear modifiers only.
        Permission::Accessibility => trusted() && CGPreflightListenEventAccess(),
        Permission::ScreenRecording => CGPreflightScreenCaptureAccess(),
        Permission::Microphone => return microphone(),
    };
    if allowed {
        Access::Allowed
    } else {
        Access::Denied
    }
}

fn trusted() -> bool {
    // SAFETY: takes nothing, only asks the system.
    unsafe { AXIsProcessTrusted() }
}

fn microphone() -> Access {
    // SAFETY: a constant of the framework's.
    let Some(audio) = (unsafe { AVMediaTypeAudio }) else {
        return Access::Denied;
    };
    // SAFETY: `audio` is one of the two media types the method takes.
    match unsafe { AVCaptureDevice::authorizationStatusForMediaType(audio) } {
        AVAuthorizationStatus::Authorized => Access::Allowed,
        AVAuthorizationStatus::NotDetermined => Access::NotAsked,
        _ => Access::Denied,
    }
}

pub fn ask_for_microphone(answered: impl FnOnce(bool) + Send + 'static) {
    // SAFETY: a constant of the framework's.
    let Some(audio) = (unsafe { AVMediaTypeAudio }) else {
        return answered(false);
    };
    let answered = Cell::new(Some(answered));
    let handler = RcBlock::new(move |yes: Bool| {
        if let Some(answered) = answered.take() {
            answered(yes.as_bool());
        }
    });
    // SAFETY: `audio` is one of the two media types the method takes. The system keeps its own
    // reference to the block and calls it once, on a thread of its own; `answered` is `Send`.
    unsafe { AVCaptureDevice::requestAccessForMediaType_completionHandler(audio, &handler) };
}

pub fn ask_for_screen_recording() {
    CGRequestScreenCaptureAccess();
}

/// Asking first puts Tyts on the page's list: without that there is nothing to turn on.
/// The microphone is asked for by `ask_for_microphone`.
pub fn open_access_settings(p: Permission) {
    let page = match p {
        Permission::Accessibility if !trusted() => {
            ask_for_trust();
            "Privacy_Accessibility"
        }
        Permission::Accessibility if !CGPreflightListenEventAccess() => {
            CGRequestListenEventAccess();
            "Privacy_ListenEvent"
        }
        Permission::Accessibility => "Privacy_Accessibility",
        Permission::ScreenRecording => {
            ask_for_screen_recording();
            "Privacy_ScreenCapture"
        }
        Permission::Microphone => "Privacy_Microphone",
    };
    // Without it the person can still open the page by hand; there is no one to tell here.
    let _ = Command::new("/usr/bin/open")
        .arg(format!(
            "x-apple.systempreferences:com.apple.preference.security?{page}"
        ))
        .status();
}

fn ask_for_trust() {
    // SAFETY: a constant of the framework's.
    let prompt = unsafe { kAXTrustedCheckOptionPrompt };
    let options = CFDictionary::from_slices(&[prompt], &[CFBoolean::new(true)]);
    // SAFETY: the dictionary holds the one documented key with its boolean.
    unsafe { AXIsProcessTrustedWithOptions(Some(options.as_opaque())) };
}
