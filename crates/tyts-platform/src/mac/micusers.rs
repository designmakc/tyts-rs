//! The processes CoreAudio says take sound, and the apps and windows they are of.

use std::ffi::c_void;
use std::ptr::{self, NonNull};

use objc2::rc::autoreleasepool;
use objc2_app_kit::{NSApplicationActivationPolicy, NSRunningApplication, NSWorkspace};
use objc2_core_audio::{
    AudioObjectGetPropertyData, AudioObjectGetPropertyDataSize, AudioObjectID,
    AudioObjectPropertyAddress, AudioObjectPropertySelector, kAudioHardwareBadObjectError,
    kAudioHardwarePropertyProcessObjectList, kAudioHardwareUnknownPropertyError,
    kAudioObjectPropertyElementMain, kAudioObjectPropertyScopeGlobal, kAudioObjectSystemObject,
    kAudioProcessPropertyBundleID, kAudioProcessPropertyIsRunningInput, kAudioProcessPropertyPID,
};
use objc2_core_foundation::{CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_graphics::{
    CGWindowListCopyWindowInfo, CGWindowListOption, kCGNullWindowID, kCGWindowLayer, kCGWindowName,
    kCGWindowOwnerPID,
};

use super::access::access;
use crate::micusers::mac::{App, Holder, users};
use crate::micusers::{Refused, Window, said};
use crate::{Access, Permission};

pub fn microphone_users() -> Option<Vec<(u32, String, Vec<String>)>> {
    autoreleasepool(|_| {
        let holders = processes()?.into_iter().map(holder);
        let holders: Vec<_> = holders
            .filter_map(Result::transpose)
            .collect::<Result<_, _>>()
            .ok()?;
        if holders.is_empty() {
            return Some(vec![]);
        }
        let own = std::process::id();
        Some(users(&holders, &apps(), &windows(), (own, &path_of(own))))
    })
}

/// macOS 14.4 and later.
#[cfg(test)]
pub fn tells_who_listens() -> bool {
    let since = objc2_foundation::NSOperatingSystemVersion {
        majorVersion: 14,
        minorVersion: 4,
        patchVersion: 0,
    };
    objc2_foundation::NSProcessInfo::processInfo().isOperatingSystemAtLeastVersion(since)
}

fn address(what: AudioObjectPropertySelector) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress {
        mSelector: what,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain,
    }
}

/// All that have to do with sound. `None` on a system older than the list.
fn processes() -> Option<Vec<AudioObjectID>> {
    const SYSTEM: AudioObjectID = kAudioObjectSystemObject as AudioObjectID;
    let list = address(kAudioHardwarePropertyProcessObjectList);
    let mut size = 0u32;
    // SAFETY: the places are ours and outlive the call.
    let told = unsafe {
        AudioObjectGetPropertyDataSize(
            SYSTEM,
            NonNull::from(&list),
            0,
            ptr::null(),
            NonNull::from(&mut size),
        )
    };
    if told != 0 {
        return None;
    }
    // Some more, for those that come meanwhile.
    let mut processes = vec![0; size as usize / size_of::<AudioObjectID>() + 16];
    let mut size = size_of_val(&processes[..]) as u32;
    // SAFETY: as above; `processes` has `size` bytes.
    let told = unsafe {
        AudioObjectGetPropertyData(
            SYSTEM,
            NonNull::from(&list),
            0,
            ptr::null(),
            NonNull::from(&mut size),
            NonNull::from(&mut processes[..]).cast::<c_void>(),
        )
    };
    processes.truncate(size as usize / size_of::<AudioObjectID>());
    (told == 0).then_some(processes)
}

/// `None` when the process takes no sound, or has ended by now.
fn holder(object: AudioObjectID) -> Result<Option<Holder>, Refused> {
    if number(object, kAudioProcessPropertyIsRunningInput)?.unwrap_or(0) == 0 {
        return Ok(None);
    }
    let Some(process) = number(object, kAudioProcessPropertyPID)? else {
        return Ok(None);
    };
    Ok(Some(Holder {
        process,
        bundle: bundle(object)?.unwrap_or_default(),
        path: path_of(process),
    }))
}

/// Of a property that is 4 bytes long.
fn number(
    object: AudioObjectID,
    what: AudioObjectPropertySelector,
) -> Result<Option<u32>, Refused> {
    let mut number = 0u32;
    let mut size = size_of_val(&number) as u32;
    // SAFETY: the places are ours and outlive the call; no more than `size` bytes are written.
    let told = unsafe {
        AudioObjectGetPropertyData(
            object,
            NonNull::from(&address(what)),
            0,
            ptr::null(),
            NonNull::from(&mut size),
            NonNull::from(&mut number).cast::<c_void>(),
        )
    };
    said(told, 0, &[kAudioHardwareBadObjectError], number)
}

fn bundle(object: AudioObjectID) -> Result<Option<String>, Refused> {
    let mut name: Option<NonNull<CFString>> = None;
    let mut size = size_of_val(&name) as u32;
    // SAFETY: as in `number`; this property is a string.
    let told = unsafe {
        AudioObjectGetPropertyData(
            object,
            NonNull::from(&address(kAudioProcessPropertyBundleID)),
            0,
            ptr::null(),
            NonNull::from(&mut size),
            NonNull::from(&mut name).cast::<c_void>(),
        )
    };
    // SAFETY: the string is ours to release, as the header says.
    let name = name.map(|name| unsafe { CFRetained::from_raw(name) });
    let name = name.map(|name| name.to_string());
    let gone = [
        kAudioHardwareBadObjectError,
        kAudioHardwareUnknownPropertyError,
    ];
    Ok(said(told, 0, &gone, name)?.flatten())
}

/// The file of a process; empty when it is not known.
fn path_of(process: u32) -> String {
    let mut path = [0u8; 4096]; // PROC_PIDPATHINFO_MAXSIZE
    // SAFETY: `path` is as long as said.
    let length = unsafe {
        proc_pidpath(
            process.cast_signed(),
            path.as_mut_ptr().cast(),
            path.len() as u32,
        )
    };
    let length = usize::try_from(length).unwrap_or(0);
    String::from_utf8_lossy(path.get(..length).unwrap_or_default()).into_owned()
}

unsafe extern "C" {
    fn proc_pidpath(process: i32, path: *mut c_void, size: u32) -> i32;
}

fn apps() -> Vec<App> {
    let app = |app: &NSRunningApplication| {
        let text = |text: Option<_>| text.map(|text: objc2::rc::Retained<_>| ns_text(&text));
        let file = app.executableURL().and_then(|url| url.lastPathComponent());
        Some(App {
            process: u32::try_from(app.processIdentifier()).ok()?,
            bundle: text(app.bundleIdentifier()).unwrap_or_default(),
            name: text(file.or_else(|| app.localizedName())).unwrap_or_default(),
            is_regular: app.activationPolicy() == NSApplicationActivationPolicy::Regular,
        })
    };
    NSWorkspace::sharedWorkspace()
        .runningApplications()
        .iter()
        .filter_map(|running| app(&running))
        .collect()
}

fn ns_text(text: &objc2_foundation::NSString) -> String {
    text.to_string()
}

/// The plain windows with their titles, those not on the screen too. None without the permission.
fn windows() -> Vec<Window> {
    if access(Permission::ScreenRecording) != Access::Allowed {
        return vec![];
    }
    let options = CGWindowListOption::OptionAll | CGWindowListOption::ExcludeDesktopElements;
    let Some(list) = CGWindowListCopyWindowInfo(options, kCGNullWindowID) else {
        return vec![];
    };
    // SAFETY: documented as an array of dictionaries with keys of strings.
    let list = unsafe { list.cast_unchecked::<CFDictionary<CFString, CFType>>() };
    let window = |window: CFRetained<CFDictionary<CFString, CFType>>| {
        // SAFETY: constants of the framework's.
        let (process, layer, name) = unsafe { (kCGWindowOwnerPID, kCGWindowLayer, kCGWindowName) };
        let number = |key: &CFString| window.get(key)?.downcast::<CFNumber>().ok()?.as_i64();
        let name = window.get(name)?.downcast::<CFString>().ok()?;
        let process = u32::try_from(number(process)?).ok()?;
        (number(layer)? == 0).then(|| (process, name.to_string()))
    };
    list.iter().filter_map(window).collect()
}

#[cfg(test)]
mod tests {
    use objc2_core_audio::kAudioHardwarePropertyTranslatePIDToProcessObject;

    use super::*;

    #[test]
    fn what_is_gone_is_passed_over_and_a_refusal_is_not() {
        const NONE: AudioObjectID = 0x7fff_fff0;
        assert_eq!(number(NONE, kAudioProcessPropertyPID), Ok(None));
        assert_eq!(bundle(NONE), Ok(None));
        assert!(matches!(holder(NONE), Ok(None)));
        // It is there, but such a property is not known: an older macOS would not say who listens.
        let system = kAudioObjectSystemObject as AudioObjectID;
        assert_eq!(number(system, kAudioProcessPropertyPID), Err(Refused));
        assert_eq!(bundle(system), Ok(None));
        // It is to be asked of a process, and none is named.
        let translate = kAudioHardwarePropertyTranslatePIDToProcessObject;
        assert_eq!(number(system, translate), Err(Refused));
    }

    /// With no one at the microphone the rest is never asked. Only counts are told.
    #[test]
    fn processes_apps_and_windows_are_read() {
        let own = std::env::current_exe().unwrap().canonicalize().unwrap();
        assert!(path_of(std::process::id()) == own.to_string_lossy());
        assert!(path_of(0).is_empty());

        let Some(objects) = processes() else {
            assert!(!tells_who_listens());
            println!("NOT CHECKED: this macOS does not say");
            return;
        };
        let known = |object: &&AudioObjectID| {
            number(**object, kAudioProcessPropertyPID)
                .unwrap()
                .is_some()
        };
        let (known, named) = (
            objects.iter().filter(known).count(),
            objects
                .iter()
                .filter_map(|&object| bundle(object).unwrap())
                .count(),
        );
        let apps = apps();
        let regular = apps.iter().filter(|app| app.is_regular).count();
        assert!(apps.iter().all(|app| !app.name.is_empty()));
        println!(
            "{} processes with sound, {known} with a number, {named} with a bundle; {} apps, \
             {regular} in the Dock; {} windows with a title",
            objects.len(),
            apps.len(),
            windows()
                .iter()
                .filter(|(_, title)| !title.is_empty())
                .count(),
        );
        // One may end meanwhile.
        assert!(known > 0 || objects.is_empty());
    }
}
