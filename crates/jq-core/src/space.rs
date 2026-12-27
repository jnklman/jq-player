//! How much room is left on a drive.

use std::path::Path;

/// How many bytes can still be written to the drive on which `path` is, or will be; `None`: the system does not say.
/// Asks the drive, so never on the show thread.
pub fn free_space(path: &Path) -> Option<u64> {
    path.ancestors().find(|dir| dir.is_dir()).and_then(free_in)
}

#[cfg(unix)]
fn free_in(dir: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let dir = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: `dir` ends with a zero, and `stat` has room for what is written; it is read only if the call succeeded.
    let stat = unsafe {
        if libc::statvfs(dir.as_ptr(), stat.as_mut_ptr()) != 0 {
            return None;
        }
        stat.assume_init()
    };
    // (Their types differ between the systems.)
    #[allow(clippy::unnecessary_cast)]
    Some((stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64))
}

#[cfg(windows)]
fn free_in(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let dir: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0;
    // SAFETY: `dir` ends with a zero, `free` lives beyond the call, and the other two may be null.
    let done =
        unsafe { GetDiskFreeSpaceExW(dir.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
    (done != 0).then_some(free)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Also for a folder that is yet to be made.
    #[test]
    fn a_drive_has_room() {
        let dir = std::env::temp_dir();
        assert!(free_space(&dir).is_some_and(|free| free > 0));
        assert!(free_space(&dir.join("jq/not/there")).is_some());
    }
}
