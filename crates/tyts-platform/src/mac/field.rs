//! The field with the keyboard, asked through Accessibility.

use std::ptr::{NonNull, null};

use objc2_application_services::{AXError, AXUIElement};
use objc2_core_foundation::{CFRetained, CFString, CFType};

use crate::FieldKind;

/// How long the program in front may take to answer; the system would wait for 6 s.
pub const ANSWERS_IN: f32 = 0.25;

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn IsSecureEventInputEnabled() -> u8;
}

pub fn field_kind() -> FieldKind {
    // SAFETY: takes nothing, only asks the system.
    if unsafe { IsSecureEventInputEnabled() } != 0 {
        return FieldKind::Password;
    }
    let focused = ask(&system(), "AXFocusedUIElement").map(|e| e.downcast::<AXUIElement>());
    let Ok(Ok(field)) = focused else {
        return FieldKind::Unknown;
    };
    match ask(&field, "AXSubrole").map(|role| role.downcast::<CFString>()) {
        Ok(Ok(role)) if role.to_string() == "AXSecureTextField" => FieldKind::Password,
        Ok(_) | Err(AXError::NoValue | AXError::AttributeUnsupported) => FieldKind::Plain,
        Err(_) => FieldKind::Unknown,
    }
}

/// What the questions about the whole system are asked of.
pub fn system() -> CFRetained<AXUIElement> {
    // SAFETY: takes nothing. On this element the time is that of all questions of the program's.
    unsafe {
        let system = AXUIElement::new_system_wide();
        system.set_messaging_timeout(ANSWERS_IN);
        system
    }
}

pub fn ask(element: &AXUIElement, attribute: &'static str) -> Result<CFRetained<CFType>, AXError> {
    let attribute = CFString::from_static_str(attribute);
    let mut value = null();
    // SAFETY: a place for one value, alive for the call; what is put there is ours to release.
    unsafe {
        let error = element.copy_attribute_value(&attribute, NonNull::from(&mut value));
        match NonNull::new(value.cast_mut()) {
            Some(value) if error == AXError::Success => Ok(CFRetained::from_raw(value)),
            _ if error == AXError::Success => Err(AXError::NoValue),
            _ => Err(error),
        }
    }
}
