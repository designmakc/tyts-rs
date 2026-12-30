//! Not written yet: the hook does not start, so all input goes past Tyts.

use crate::{Access, HookError, HookEvent, Permission, Verdict};

pub struct Running;

pub fn start(
    _handler: impl FnMut(HookEvent) -> Verdict + Send + 'static,
) -> Result<Running, HookError> {
    Err(HookError::System(0))
}

pub fn access(p: Permission) -> Access {
    match p {
        Permission::Microphone => Access::NotAsked,
        Permission::Accessibility | Permission::ScreenRecording => Access::Allowed,
    }
}

pub fn open_access_settings(_p: Permission) {}
