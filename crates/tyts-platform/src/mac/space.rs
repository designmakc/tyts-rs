use std::path::Path;

use objc2::rc::autoreleasepool;
use objc2_foundation::{NSFileManager, NSFileSystemFreeSize, NSNumber, NSString};

/// Of a folder that is there.
pub fn free_space(folder: &Path) -> Option<u64> {
    autoreleasepool(|_| {
        let folder = NSString::from_str(folder.to_str()?);
        let all = NSFileManager::defaultManager()
            .attributesOfFileSystemForPath_error(&folder)
            .ok()?;
        // SAFETY: a constant of the framework's.
        let free = all.objectForKey(unsafe { NSFileSystemFreeSize })?;
        Some(free.downcast::<NSNumber>().ok()?.as_u64())
    })
}
