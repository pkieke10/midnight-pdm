use anyhow::{ensure, Context, Result};
use std::ffi::OsString;
use std::fs::{self, File, Metadata};
use std::io::{ErrorKind, Write};
use std::path::{Component, Path, PathBuf};

pub(crate) fn is_link(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    meta.file_type().is_symlink()
}

pub(super) fn metadata(path: &Path) -> Result<Option<Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(!is_link(&meta), "symlink at {}", path.display());
            Ok(Some(meta))
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("accessing {}", path.display())),
    }
}

pub(super) fn directory(path: &Path) -> Result<bool> {
    let Some(meta) = metadata(path)? else {
        return Ok(false);
    };
    ensure!(meta.is_dir(), "expected directory at {}", path.display());
    Ok(true)
}

pub(super) fn regular(path: &Path) -> Result<Option<Metadata>> {
    let meta = metadata(path)?;
    if let Some(m) = &meta {
        ensure!(m.is_file(), "expected regular file at {}", path.display());
    }
    Ok(meta)
}

pub(super) fn required(path: &Path) -> Result<Metadata> {
    regular(path)?.with_context(|| format!("missing file {}", path.display()))
}

pub(super) fn sync_dir(path: &Path) -> Result<()> {
    #[cfg(unix)]
    File::open(path)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

pub(super) fn create_dir(path: &Path) -> Result<()> {
    if !directory(path)? {
        let parent = path.parent().context("directory has no parent")?;
        create_dir(parent)?;
        match fs::create_dir(path) {
            Ok(()) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
                }
                sync_dir(parent)?;
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists && directory(path)? => {}
            Err(e) => return Err(e).with_context(|| format!("creating {}", path.display())),
        }
    }
    Ok(())
}

/// Resolve existing ancestors, even for a path that has not been created yet.
pub(crate) fn resolved(path: &Path) -> Result<PathBuf> {
    let path = std::path::absolute(path)?;
    let mut base = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                base.pop();
            }
            Component::Normal(_) => {
                base.push(part);
                match fs::canonicalize(&base) {
                    Ok(real) => base = real,
                    Err(e) if e.kind() == ErrorKind::NotFound => {
                        ensure!(
                            fs::symlink_metadata(&base)
                                .is_err_and(|e| e.kind() == ErrorKind::NotFound),
                            "unresolvable path {}",
                            base.display()
                        );
                    }
                    Err(e) => {
                        return Err(e).with_context(|| format!("resolving {}", base.display()))
                    }
                }
            }
            _ => base.push(part),
        }
    }
    Ok(base)
}

pub(super) fn overlaps(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

pub(super) fn temporary_name(name: &str) -> bool {
    name.strip_prefix(".pdm-write-").is_some_and(|suffix| {
        suffix.len() == 6 && suffix.bytes().all(|b| b.is_ascii_alphanumeric())
    })
}

pub(super) fn atomic(path: &Path, write: impl FnOnce(&mut File) -> Result<()>) -> Result<()> {
    let parent = path.parent().context("file has no parent")?;
    let mut temp = tempfile::Builder::new()
        .prefix(".pdm-write-")
        .tempfile_in(parent)?;
    write(temp.as_file_mut())?;
    temp.as_file().sync_all()?;
    temp.persist(path)?;
    sync_dir(parent)
}

pub(super) fn write_json(path: &Path, value: &impl serde::Serialize) -> Result<()> {
    atomic(path, |f| {
        serde_json::to_writer(f, value)?;
        Ok(())
    })
}

pub(super) fn write_bytes(path: &Path, bytes: &[u8]) -> Result<()> {
    atomic(path, |f| Ok(f.write_all(bytes)?))
}

pub(crate) fn sqlite_sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut name = OsString::from(path.as_os_str());
    name.push(suffix);
    PathBuf::from(name)
}

pub(super) fn publish_restore(staged: &Path, dest: &Path) -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::ffi::OsStrExt;
        let src = std::ffi::CString::new(staged.as_os_str().as_bytes())?;
        let dst = std::ffi::CString::new(dest.as_os_str().as_bytes())?;
        // Both C strings live across the call. Refuse replacement atomically.
        let result = unsafe {
            libc::renameat2(
                libc::AT_FDCWD,
                src.as_ptr(),
                libc::AT_FDCWD,
                dst.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        if result != 0 {
            return Err(std::io::Error::last_os_error()).context("publishing restored data");
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        ensure!(
            metadata(dest)?.is_none(),
            "restore destination already exists"
        );
        // Directory rename cannot replace a populated directory. Windows
        // also refuses an existing empty directory.
        fs::rename(staged, dest)?;
    }
    sync_dir(dest.parent().context("restore destination has no parent")?)
}

/// A repository is confined to its configured volume. In particular, an
/// internal bind mount on Linux could otherwise alias live object storage.
pub(super) struct Mount {
    #[cfg(unix)]
    id: u64,
}

impl Mount {
    pub(super) fn at(path: &Path) -> Result<Self> {
        #[cfg(unix)]
        return Ok(Self {
            id: mount_id(path)?,
        });
        #[cfg(not(unix))]
        {
            let _ = path;
            Ok(Self {})
        }
    }

    pub(super) fn check(&self, path: &Path) -> Result<()> {
        #[cfg(unix)]
        ensure!(
            mount_id(path)? == self.id,
            "unexpected mount inside backup repository at {}",
            path.display()
        );
        #[cfg(not(unix))]
        let _ = path;
        Ok(())
    }
}

#[cfg(unix)]
fn mount_id(path: &Path) -> Result<u64> {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::ffi::OsStrExt;
        let name = std::ffi::CString::new(path.as_os_str().as_bytes())?;
        let mut stat = std::mem::MaybeUninit::<libc::statx>::uninit();
        // statx initializes its output on success; the C path stays live.
        let result = unsafe {
            libc::statx(
                libc::AT_FDCWD,
                name.as_ptr(),
                libc::AT_SYMLINK_NOFOLLOW | libc::AT_NO_AUTOMOUNT,
                libc::STATX_MNT_ID,
                stat.as_mut_ptr(),
            )
        };
        if result == 0 {
            let stat = unsafe { stat.assume_init() };
            if stat.stx_mask & libc::STATX_MNT_ID != 0 {
                return Ok(stat.stx_mnt_id);
            }
        } else {
            let error = std::io::Error::last_os_error();
            if !matches!(
                error.raw_os_error(),
                Some(libc::ENOSYS | libc::EINVAL | libc::EOPNOTSUPP)
            ) {
                return Err(error).with_context(|| format!("checking mount of {}", path.display()));
            }
        }
    }
    use std::os::unix::fs::MetadataExt;
    Ok(fs::symlink_metadata(path)?.dev())
}
