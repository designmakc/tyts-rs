use std::path::Path;

use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::core::HSTRING;

/// Of a folder that is there, within the person's quota.
pub fn free_space(folder: &Path) -> Option<u64> {
    let mut free = 0u64;
    // SAFETY: the place for the number is ours and outlives the call.
    unsafe { GetDiskFreeSpaceExW(&HSTRING::from(folder), Some(&mut free), None, None) }.ok()?;
    Some(free)
}
