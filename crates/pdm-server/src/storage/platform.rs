use anyhow::{Context, Result};
use std::path::Path;

pub(super) struct Capacity {
    pub total: u64,
    pub available: u64,
    pub identity: String,
}

#[cfg(unix)]
pub(super) fn capacity(path: &Path) -> Result<Capacity> {
    use std::os::unix::{ffi::OsStrExt, fs::MetadataExt};
    let meta = std::fs::metadata(path)?;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    let mut stats = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // statvfs fills the buffer on success and does not retain either pointer.
    if unsafe { libc::statvfs(path.as_ptr(), stats.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error()).context("reading filesystem capacity");
    }
    let stats = unsafe { stats.assume_init() };
    fn bytes(blocks: impl Into<u128>, block_size: impl Into<u128>) -> u64 {
        (blocks.into().saturating_mul(block_size.into())).min(u64::MAX as u128) as u64
    }
    Ok(Capacity {
        total: bytes(stats.f_blocks, stats.f_frsize),
        available: bytes(stats.f_bavail, stats.f_frsize),
        identity: meta.dev().to_string(),
    })
}

#[cfg(windows)]
pub(super) fn capacity(path: &Path) -> Result<Capacity> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetVolumePathNameW};

    let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut volume = vec![0u16; 32768];
    let (mut available, mut total) = (0, 0);
    // Win32 writes to the supplied buffers and does not retain pointers.
    unsafe {
        if GetVolumePathNameW(path.as_ptr(), volume.as_mut_ptr(), volume.len() as u32) == 0
            || GetDiskFreeSpaceExW(
                path.as_ptr(),
                &mut available,
                &mut total,
                std::ptr::null_mut(),
            ) == 0
        {
            return Err(std::io::Error::last_os_error()).context("reading filesystem capacity");
        }
    }
    let len = volume
        .iter()
        .position(|&c| c == 0)
        .context("invalid volume name")?;
    Ok(Capacity {
        total,
        available,
        identity: String::from_utf16_lossy(&volume[..len]).to_lowercase(),
    })
}

#[cfg(not(any(unix, windows)))]
pub(super) fn capacity(_path: &Path) -> Result<Capacity> {
    anyhow::bail!("filesystem capacity is unavailable on this platform")
}
