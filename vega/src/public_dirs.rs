//! Public executable operations are relative to pinned, validated directories.
use super::{file_digest, unique, Entry, Result};
use serde_json::{json, Value};
use std::ffi::CString;
use std::fs::{self, File};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};

struct Directory {
    physical: PathBuf,
    fd: Option<File>,
}
pub(super) struct PublicDirs {
    bin: Directory,
    shims: Directory,
    consent: Vec<PathBuf>,
    logical: [PathBuf; 2],
}

fn cstr(path: &Path) -> io::Result<CString> {
    CString::new(path.as_os_str().as_bytes()).map_err(io::Error::other)
}
fn checked(rc: libc::c_int) -> io::Result<()> {
    if rc == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
fn file_from_fd(fd: libc::c_int) -> io::Result<File> {
    if fd == -1 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the successful open returned a new, owned descriptor.
    Ok(unsafe { File::from_raw_fd(fd) })
}
/// Resolve existing ancestors, preserving missing components for a fresh install.
fn physical_path(path: &Path) -> io::Result<PathBuf> {
    let mut ancestor = path;
    let mut missing = Vec::new();
    loop {
        match ancestor.canonicalize() {
            Ok(mut physical) => {
                for name in missing.iter().rev() {
                    physical.push(name);
                }
                return Ok(physical);
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                missing.push(ancestor.file_name().ok_or(e)?);
                ancestor = ancestor.parent().unwrap();
            }
            Err(e) => return Err(e),
        }
    }
}
impl Directory {
    /// Walk the resolved path without following any component. A symlink swap
    /// between canonicalization and open fails; later renames cannot retarget fd.
    fn open(physical: PathBuf, create: bool) -> io::Result<Self> {
        let mut dir = File::open("/")?;
        for component in physical.components() {
            let Component::Normal(name) = component else {
                if component == Component::RootDir {
                    continue;
                }
                return Err(io::Error::other(
                    "physical directory must be absolute and normalized",
                ));
            };
            let name = cstr(Path::new(name))?;
            let open = || {
                // SAFETY: dir and name remain valid for openat; no component is followed.
                file_from_fd(unsafe {
                    libc::openat(
                        dir.as_raw_fd(),
                        name.as_ptr(),
                        libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                    )
                })
            };
            let next = match open() {
                Ok(next) => next,
                Err(e) if e.kind() == io::ErrorKind::NotFound && create => {
                    // SAFETY: valid directory descriptor and terminated single component.
                    let rc = unsafe { libc::mkdirat(dir.as_raw_fd(), name.as_ptr(), 0o755) };
                    if rc == -1 && io::Error::last_os_error().kind() != io::ErrorKind::AlreadyExists
                    {
                        return Err(io::Error::last_os_error());
                    }
                    open()?
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    return Ok(Self { physical, fd: None })
                }
                Err(e) => return Err(e),
            };
            dir = next;
        }
        Ok(Self {
            physical,
            fd: Some(dir),
        })
    }
    fn fd(&self) -> io::Result<libc::c_int> {
        self.fd
            .as_ref()
            .map(AsRawFd::as_raw_fd)
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
    }
    fn file(&self, name: &CString) -> io::Result<File> {
        // SAFETY: fd and name are valid. O_NONBLOCK prevents waiting on a FIFO.
        let file = file_from_fd(unsafe {
            libc::openat(
                self.fd()?,
                name.as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
            )
        })?;
        if !file.metadata()?.is_file() {
            return Err(io::Error::other("not a regular file"));
        }
        Ok(file)
    }
    fn read_link(&self, name: &CString) -> io::Result<PathBuf> {
        use std::os::unix::ffi::OsStringExt;
        let mut bytes = vec![0; 65536];
        // SAFETY: bytes is writable for its length; fd and name are valid.
        let n = unsafe {
            libc::readlinkat(
                self.fd()?,
                name.as_ptr(),
                bytes.as_mut_ptr().cast(),
                bytes.len(),
            )
        };
        if n == -1 {
            return Err(io::Error::last_os_error());
        }
        if n as usize == bytes.len() {
            return Err(io::Error::other("symlink target too long"));
        }
        bytes.truncate(n as usize);
        Ok(std::ffi::OsString::from_vec(bytes).into())
    }
    fn identity(&self, name: &CString) -> Result<Option<Value>> {
        if self.fd.is_none() {
            return Ok(None);
        }
        let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
        // SAFETY: valid fd/name and writable stat; the leaf is not followed.
        let rc = unsafe {
            libc::fstatat(
                self.fd()?,
                name.as_ptr(),
                stat.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        if rc == -1 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::NotFound {
                return Ok(None);
            }
            return Err(e.into());
        }
        // SAFETY: fstatat initialized stat on success.
        let stat = unsafe { stat.assume_init() };
        Ok(Some(match stat.st_mode & libc::S_IFMT {
            libc::S_IFLNK => json!({"target": self.read_link(name)?}),
            libc::S_IFREG => json!({"sha256": file_digest(&mut self.file(name)?)?}),
            _ => json!({"kind": "non-regular"}),
        }))
    }
    fn rename(&self, pending: &CString, name: &CString) -> io::Result<()> {
        // SAFETY: both single-component names and the pinned fd are valid.
        checked(unsafe {
            libc::renameat(self.fd()?, pending.as_ptr(), self.fd()?, name.as_ptr())
        })?;
        self.fd.as_ref().unwrap().sync_all()
    }
}
impl PublicDirs {
    pub(super) fn open(home: &Path, allowed: &[PathBuf], create: bool) -> Result<Self> {
        let canonical_home = home.canonicalize()?;
        let logical = [
            home.join(".local/bin"),
            home.join(".local/share/vega/shims/bin"),
        ];
        let physical = [physical_path(&logical[0])?, physical_path(&logical[1])?];
        // Validate both destinations before creating anything. HOME aliases outside
        // the prefix (e.g. macOS /var) are harmless; links inside .local need consent.
        for (path, resolved) in logical.iter().zip(&physical) {
            let expected = canonical_home.join(path.strip_prefix(home)?);
            if *resolved != expected && !allowed.contains(resolved) {
                return Err(format!("public directory {} resolves through a symlink inside the prefix to physical path {}; review it and repeat with --allow-physical {}", path.display(), resolved.display(), super::shell_word(&resolved.to_string_lossy())).into());
            }
        }
        let consent = physical
            .iter()
            .filter(|p| allowed.contains(p))
            .cloned()
            .collect();
        Ok(Self {
            consent,
            logical,
            bin: Directory::open(physical[0].clone(), create)?,
            shims: Directory::open(physical[1].clone(), create)?,
        })
    }
    pub(super) fn logical_path(&self, path: &Path) -> Option<PathBuf> {
        [&self.bin, &self.shims]
            .iter()
            .position(|d| path.parent() == Some(d.physical.as_path()))
            .and_then(|i| path.file_name().map(|name| self.logical[i].join(name)))
    }
    pub(super) fn consent_flags(&self) -> String {
        self.consent
            .iter()
            .map(|p| {
                format!(
                    " --allow-physical {}",
                    super::shell_word(&p.to_string_lossy())
                )
            })
            .collect()
    }
    pub(super) fn locations(&self) -> std::collections::BTreeMap<String, PathBuf> {
        [
            ("bin".into(), self.bin.physical.clone()),
            ("shims".into(), self.shims.physical.clone()),
        ]
        .into()
    }
    pub(super) fn path(&self, key: &str) -> PathBuf {
        match key.strip_prefix("shims/") {
            Some(name) => self.shims.physical.join(name),
            None => self.bin.physical.join(key),
        }
    }
    pub(super) fn contains(&self, path: &Path) -> bool {
        [&self.bin.physical, &self.shims.physical]
            .iter()
            .any(|d| path.parent() == Some(d.as_path()))
    }
    fn at(&self, path: &Path) -> io::Result<(&Directory, CString)> {
        let dir = [&self.bin, &self.shims]
            .into_iter()
            .find(|d| path.parent() == Some(d.physical.as_path()))
            .ok_or_else(|| io::Error::other("path outside validated public directories"))?;
        let name = path
            .file_name()
            .ok_or_else(|| io::Error::other("missing public name"))?;
        Ok((dir, cstr(Path::new(name))?))
    }
    pub(super) fn regular_file(&self, path: &Path) -> io::Result<File> {
        let (dir, name) = self.at(path)?;
        dir.file(&name)
    }
    pub(super) fn regular_executable(&self, path: &Path) -> bool {
        self.regular_file(path)
            .and_then(|f| f.metadata())
            .is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
    }
    pub(super) fn identity(&self, path: &Path) -> Result<Option<Value>> {
        let (dir, name) = self.at(path)?;
        dir.identity(&name)
    }
    pub(super) fn read_link(&self, path: &Path) -> io::Result<PathBuf> {
        let (dir, name) = self.at(path)?;
        dir.read_link(&name)
    }
    pub(super) fn stage(&self, source: &Path, dest: &Path) -> Result<Entry> {
        let mut file = self.regular_file(source)?;
        if file.metadata()?.permissions().mode() & 0o111 == 0 {
            return Err("legacy file is not executable".into());
        }
        fs::create_dir_all(dest.parent().unwrap())?;
        let mut target = File::create(dest)?;
        io::copy(&mut file, &mut target)?;
        target.set_permissions(fs::Permissions::from_mode(0o755))?;
        target.sync_all()?;
        super::sync_dir(dest.parent().unwrap())?;
        let entry = Entry {
            artifact: dest.into(),
            sha256: super::digest(dest)?,
            revision: None,
        };
        super::verify(&entry)?;
        Ok(entry)
    }
    pub(super) fn atomic_link(&self, target: &Path, dest: &Path) -> Result<()> {
        let (dir, name) = self.at(dest)?;
        let pending = cstr(Path::new(&format!(".vega-link-{}", unique())))?;
        let target = cstr(target)?;
        // SAFETY: target/name strings and pinned directory fd are valid.
        checked(unsafe { libc::symlinkat(target.as_ptr(), dir.fd()?, pending.as_ptr()) })?;
        dir.rename(&pending, &name)?;
        Ok(())
    }
    /// Publish the post inode atomically, retaining the cross-filesystem fallback.
    pub(super) fn atomic_executable(
        &self,
        entry: &Entry,
        dest: &Path,
        force_copy: bool,
    ) -> Result<()> {
        use std::os::unix::fs::MetadataExt;
        let (dir, name) = self.at(dest)?;
        if let Ok(public) = dir.file(&name) {
            let public = public.metadata()?;
            let source = super::regular_file(&entry.artifact)?.metadata()?;
            if public.dev() == source.dev() && public.ino() == source.ino() {
                return Ok(());
            }
        }
        let pending = cstr(Path::new(&format!(".vega-post-{}", unique())))?;
        let source = cstr(&entry.artifact)?;
        // SAFETY: absolute generation source and pinned destination fd/name are valid.
        let linked = !force_copy
            && unsafe {
                libc::linkat(
                    libc::AT_FDCWD,
                    source.as_ptr(),
                    dir.fd()?,
                    pending.as_ptr(),
                    0,
                )
            } == 0;
        if !linked {
            // SAFETY: exclusive creation in the pinned directory, with no followed leaf.
            let mut file = file_from_fd(unsafe {
                libc::openat(
                    dir.fd()?,
                    pending.as_ptr(),
                    libc::O_RDWR
                        | libc::O_CREAT
                        | libc::O_EXCL
                        | libc::O_NOFOLLOW
                        | libc::O_CLOEXEC,
                    0o755,
                )
            })?;
            io::copy(&mut super::regular_file(&entry.artifact)?, &mut file)?;
            file.set_permissions(fs::Permissions::from_mode(0o755))?;
            file.sync_all()?;
            use std::io::{Seek, SeekFrom};
            file.seek(SeekFrom::Start(0))?;
            if file_digest(&mut file)? != entry.sha256 {
                return Err(
                    "post image changed while copying; restore the generation and recover".into(),
                );
            }
        }
        dir.rename(&pending, &name)?;
        Ok(())
    }
    pub(super) fn remove(&self, path: &Path) -> Result<()> {
        let (dir, name) = self.at(path)?;
        // SAFETY: valid pinned fd and single-component name.
        checked(unsafe { libc::unlinkat(dir.fd()?, name.as_ptr(), 0) })?;
        dir.fd.as_ref().unwrap().sync_all()?;
        Ok(())
    }
    #[cfg(test)]
    pub(super) fn for_test(path: &Path) -> Result<Self> {
        Ok(Self {
            consent: Vec::new(),
            logical: [path.into(), path.into()],
            bin: Directory::open(path.into(), false)?,
            shims: Directory::open(path.into(), false)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn ancestor_replacement_cannot_redirect_opened_public_directories() {
        for relative in [".local/bin", ".local/share/vega/shims/bin"] {
            let temp = tempfile::tempdir().unwrap();
            let home = temp.path().canonicalize().unwrap();
            let dirs = PublicDirs::open(&home, &[], true).unwrap();
            let key = if relative.ends_with("shims/bin") {
                "shims/git"
            } else {
                "vega-mux"
            };
            let public = dirs.path(key);
            fs::write(&public, "reviewed bytes").unwrap();
            fs::set_permissions(&public, fs::Permissions::from_mode(0o755)).unwrap();
            let expected = dirs.identity(&public).unwrap();
            let logical = home.join(relative);
            let saved = home.join("saved");
            let outside = home.join("outside");
            fs::create_dir(&outside).unwrap();
            let leaf = public.file_name().unwrap();
            fs::write(outside.join(leaf), "unowned outside bytes").unwrap();
            fs::rename(&logical, &saved).unwrap();
            symlink(&outside, &logical).unwrap();
            // Hashing, attestation opens, migration copy, publication and retirement
            // all retain the validated directory, despite the replaced ancestor.
            assert_eq!(dirs.identity(&public).unwrap(), expected);
            let mut reviewed = dirs.regular_file(&public).unwrap();
            assert_eq!(
                file_digest(&mut reviewed).unwrap(),
                expected.as_ref().unwrap()["sha256"]
            );
            let staged = dirs.stage(&public, &home.join("staged/image")).unwrap();
            assert_eq!(staged.sha256, expected.as_ref().unwrap()["sha256"]);
            dirs.atomic_executable(&staged, &public, true).unwrap();
            assert_eq!(
                fs::read_to_string(outside.join(leaf)).unwrap(),
                "unowned outside bytes"
            );
            dirs.atomic_link(Path::new("/new/generation"), &public)
                .unwrap();
            assert_eq!(
                fs::read_link(saved.join(leaf)).unwrap(),
                Path::new("/new/generation")
            );
            assert_eq!(
                dirs.read_link(&public).unwrap(),
                Path::new("/new/generation")
            );
            dirs.remove(&public).unwrap();
            assert!(!saved.join(leaf).is_symlink());
            assert_eq!(
                fs::read_to_string(outside.join(leaf)).unwrap(),
                "unowned outside bytes"
            );
        }
    }
}
