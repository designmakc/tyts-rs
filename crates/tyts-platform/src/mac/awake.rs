//! An activity the system waits for.

use objc2::rc::Retained;
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};

pub struct Awake(Retained<ProtocolObject<dyn NSObjectProtocol>>);

impl Awake {
    #[allow(clippy::unnecessary_wraps)] // Windows may refuse
    pub fn keep() -> Option<Awake> {
        // Begun by the person: so the system does not slow Tyts down either.
        let how = NSActivityOptions::UserInitiated;
        let why = NSString::from_str("Recording a call");
        Some(Awake(
            NSProcessInfo::processInfo().beginActivityWithOptions_reason(how, &why),
        ))
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        // SAFETY: it is what `beginActivity` gave, and it is ended once.
        unsafe { NSProcessInfo::processInfo().endActivity(&self.0) };
    }
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;

    /// Whether this process keeps the computer awake, by the system's own word.
    fn keeps() -> bool {
        let told = Command::new("/usr/bin/pmset")
            .args(["-g", "assertions"])
            .output()
            .unwrap();
        let own = format!("pid {}(", std::process::id());
        String::from_utf8_lossy(&told.stdout)
            .lines()
            .any(|line| line.contains(&own) && line.contains("PreventUserIdleSystemSleep"))
    }

    #[test]
    fn the_computer_is_kept_awake_until_it_is_dropped() {
        assert!(!keeps());
        let (one, two) = (Awake::keep().unwrap(), Awake::keep().unwrap());
        assert!(keeps());
        drop(one);
        assert!(keeps());
        drop(two);
        assert!(!keeps());
    }
}
