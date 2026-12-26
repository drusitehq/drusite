// SPDX-License-Identifier: AGPL-3.0-or-later

//! A folder on this computer whose contents other people may write (kept in Git, or shared), read
//! and written without leaving it.
//!
//! Every path is relative, with `/` between its parts, and each part is opened from the one before
//! without following a link: a link inside the folder could point anywhere on the disk. The folder
//! itself is the person's own choice, and may be one.

use std::fs::File;
use std::io::{Error, ErrorKind, Read as _, Result, Write as _};
use std::path::{Path, PathBuf};

/// What the names of unfinished files end with; they start with a dot, so nothing takes them in.
const UNFINISHED: &str = ".drusite-tmp";

/// A file's modification time (Unix nanoseconds) and size.
pub(crate) type Stamp = (i64, i64);

pub(crate) fn stamp(meta: &std::fs::Metadata) -> Stamp {
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| i64::try_from(d.as_nanos()).unwrap_or(i64::MAX));
    (mtime, i64::try_from(meta.len()).unwrap_or(i64::MAX))
}

/// Whether `part` is one plain name, on Windows (`windows`) too: there `\` parts a path, and `:`
/// follows a drive's letter or names a hidden stream.
pub(crate) fn is_name(part: &str, windows: bool) -> bool {
    !matches!(part, "" | "." | "..")
        && !part.contains(['/', '\\', '\0'])
        && !(windows && part.contains(':'))
}

fn refused(rel: &str) -> Error {
    Error::new(
        ErrorKind::InvalidInput,
        format!("{rel} isn't a path inside the folder"),
    )
}

fn a_link(name: &str) -> Error {
    Error::new(
        ErrorKind::InvalidInput,
        format!("{name} is a link, which Drusite doesn't follow"),
    )
}

/// The folders on the way to `rel`, and its own name.
fn split(rel: &str) -> Result<(Vec<&str>, &str)> {
    let mut parts: Vec<&str> = rel.split('/').collect();
    if !parts.iter().all(|p| is_name(p, cfg!(windows))) {
        return Err(refused(rel));
    }
    let name = parts.pop().ok_or_else(|| refused(rel))?;
    Ok((parts, name))
}

#[derive(Debug)]
pub(crate) struct Folder {
    root: PathBuf,
}

impl Folder {
    pub(crate) fn new(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
        }
    }

    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    /// Opens the ordinary file at `rel` to read.
    pub(crate) fn open(&self, rel: &str) -> Result<File> {
        let (dirs, name) = split(rel)?;
        let file = sys::Dir::enter(&self.root, &dirs, false)?.open(name)?;
        if !file.metadata()?.is_file() {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                format!("{rel} isn't a file"),
            ));
        }
        Ok(file)
    }

    pub(crate) fn read(&self, rel: &str) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        self.open(rel)?.read_to_end(&mut bytes)?;
        Ok(bytes)
    }

    /// The bytes of the file at `rel`, or `None` if it's over `max`.
    pub(crate) fn read_up_to(&self, rel: &str, max: u64) -> Result<Option<Vec<u8>>> {
        let file = self.open(rel)?;
        let mut bytes = Vec::new();
        file.take(max.saturating_add(1)).read_to_end(&mut bytes)?;
        Ok((bytes.len() as u64 <= max).then_some(bytes))
    }

    pub(crate) fn read_to_string(&self, rel: &str) -> Result<String> {
        String::from_utf8(self.read(rel)?).map_err(|e| Error::new(ErrorKind::InvalidData, e))
    }

    /// Whether there's an ordinary file at `rel`.
    pub(crate) fn is_file(&self, rel: &str) -> bool {
        self.open(rel).is_ok()
    }

    /// The stamp of the file at `rel` now, or `None` if there's none.
    pub(crate) fn stamp(&self, rel: &str) -> Option<Stamp> {
        self.open(rel)
            .and_then(|f| f.metadata())
            .ok()
            .map(|m| stamp(&m))
    }

    /// Writes a file by renaming a finished one over it, so nobody reads half a file, making the
    /// folders on the way. Returns the stamp of what it wrote, taken before the rename (which keeps
    /// it): a stamp taken after could be of someone else's write in between, and that write would
    /// never be read.
    pub(crate) fn write(&self, rel: &str, bytes: &[u8]) -> Result<Stamp> {
        let (dirs, name) = split(rel)?;
        let dir = sys::Dir::enter(&self.root, &dirs, true)?;
        // A name nobody can have put something at.
        let mut random = [0u8; 16];
        getrandom::fill(&mut random).map_err(|e| Error::other(e.to_string()))?;
        let unfinished = format!(".{:032x}{UNFINISHED}", u128::from_le_bytes(random));
        // Closed again before the rename.
        let written = {
            let mut file = dir.create(&unfinished)?;
            file.write_all(bytes)
                .and_then(|()| file.metadata())
                .map(|m| stamp(&m))
        };
        let done = written.and_then(|w| dir.rename(&unfinished, name).map(|()| w));
        if done.is_err() {
            let _ = dir.remove(&unfinished);
        }
        done
    }

    /// Deletes the file at `rel` if it's as it was at `at`.
    pub(crate) fn remove_unchanged(&self, rel: &str, at: Stamp) -> Result<()> {
        let (dirs, name) = split(rel)?;
        let dir = sys::Dir::enter(&self.root, &dirs, false)?;
        if stamp(&dir.open(name)?.metadata()?) == at {
            dir.remove(name)?;
        }
        Ok(())
    }
}

/// Each folder held open while what's in it is used, so one swapped for a link meanwhile changes
/// nothing.
#[cfg(unix)]
mod sys {
    use std::fs::File;
    use std::io::Result;
    use std::os::fd::OwnedFd;
    use std::path::Path;

    use rustix::fs::{AtFlags, CWD, Mode, OFlags, mkdirat, openat, renameat, unlinkat};
    use rustix::io::Errno;

    pub(super) struct Dir(OwnedFd);

    fn why(name: &str, e: Errno) -> std::io::Error {
        // What opening a link says: LOOP for a file, NOTDIR for a folder.
        if e == Errno::LOOP || e == Errno::NOTDIR {
            super::a_link(name)
        } else {
            e.into()
        }
    }

    impl Dir {
        pub(super) fn enter(root: &Path, dirs: &[&str], make: bool) -> Result<Self> {
            let folder = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
            let mut at = openat(CWD, root, folder, Mode::empty())?;
            for name in dirs {
                let next = openat(&at, *name, folder | OFlags::NOFOLLOW, Mode::empty());
                at = match next {
                    Err(Errno::NOENT) if make => {
                        match mkdirat(&at, *name, Mode::from_raw_mode(0o777)) {
                            Ok(()) | Err(Errno::EXIST) => {}
                            Err(e) => return Err(e.into()),
                        }
                        openat(&at, *name, folder | OFlags::NOFOLLOW, Mode::empty())
                    }
                    other => other,
                }
                .map_err(|e| why(name, e))?;
            }
            Ok(Self(at))
        }

        pub(super) fn open_file(&self, name: &str, flags: OFlags) -> Result<File> {
            let flags = flags | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            openat(&self.0, name, flags, Mode::from_raw_mode(0o666))
                .map(File::from)
                .map_err(|e| why(name, e))
        }

        pub(super) fn open(&self, name: &str) -> Result<File> {
            // Not waiting on a pipe someone put there.
            self.open_file(name, OFlags::RDONLY | OFlags::NONBLOCK)
        }

        pub(super) fn create(&self, name: &str) -> Result<File> {
            self.open_file(name, OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL)
        }

        pub(super) fn rename(&self, from: &str, to: &str) -> Result<()> {
            Ok(renameat(&self.0, from, &self.0, to)?)
        }

        pub(super) fn remove(&self, name: &str) -> Result<()> {
            Ok(unlinkat(&self.0, name, AtFlags::empty())?)
        }
    }
}

/// Without a way to open a file from its folder in the standard library: each part is looked at
/// first, and a link refused.
#[cfg(not(unix))]
mod sys {
    use std::fs::{File, OpenOptions};
    use std::io::{ErrorKind, Result};
    use std::path::{Path, PathBuf};

    pub(super) struct Dir(PathBuf);

    /// Opens a link itself rather than what it points at.
    #[cfg(windows)]
    fn unfollowed(options: &mut OpenOptions) -> &mut OpenOptions {
        use std::os::windows::fs::OpenOptionsExt as _;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
    }

    #[cfg(not(windows))]
    fn unfollowed(options: &mut OpenOptions) -> &mut OpenOptions {
        options
    }

    impl Dir {
        pub(super) fn enter(root: &Path, dirs: &[&str], make: bool) -> Result<Self> {
            let mut at = root.to_path_buf();
            for name in dirs {
                at.push(name);
                let meta = match std::fs::symlink_metadata(&at) {
                    Err(e) if e.kind() == ErrorKind::NotFound && make => {
                        match std::fs::create_dir(&at) {
                            Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err(e),
                            _ => std::fs::symlink_metadata(&at)?,
                        }
                    }
                    other => other?,
                };
                // A junction counts as a link here too.
                if meta.file_type().is_symlink() || !meta.is_dir() {
                    return Err(super::a_link(name));
                }
            }
            Ok(Self(at))
        }

        pub(super) fn open(&self, name: &str) -> Result<File> {
            let path = self.0.join(name);
            if std::fs::symlink_metadata(&path)?.file_type().is_symlink() {
                return Err(super::a_link(name));
            }
            let file = unfollowed(OpenOptions::new().read(true)).open(path)?;
            if file.metadata()?.file_type().is_symlink() {
                return Err(super::a_link(name));
            }
            Ok(file)
        }

        pub(super) fn create(&self, name: &str) -> Result<File> {
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(self.0.join(name))
        }

        pub(super) fn rename(&self, from: &str, to: &str) -> Result<()> {
            std::fs::rename(self.0.join(from), self.0.join(to))
        }

        pub(super) fn remove(&self, name: &str) -> Result<()> {
            std::fs::remove_file(self.0.join(name))
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::os::unix::fs::symlink;

    use super::*;

    #[test]
    fn nothing_outside_the_folder_is_read_written_or_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let (inside, outside) = (dir.path().join("in"), dir.path().join("out"));
        std::fs::create_dir_all(&inside).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("key"), "secret").unwrap();
        symlink(outside.join("key"), inside.join("pic.png")).unwrap();
        symlink(&outside, inside.join("dir")).unwrap();
        let folder = Folder::new(&inside);

        for path in [
            "pic.png",
            "dir/key",
            "../out/key",
            "/etc/hosts",
            "a//b",
            ".",
        ] {
            assert!(folder.read(path).is_err(), "{path}");
            assert!(!folder.is_file(path) && folder.stamp(path).is_none());
        }
        let was = stamp(&std::fs::metadata(outside.join("key")).unwrap());
        assert!(folder.write("dir/key", b"x").is_err());
        assert!(folder.write("dir/new/key", b"x").is_err());
        assert!(folder.remove_unchanged("dir/key", was).is_err());
        assert_eq!(std::fs::read(outside.join("key")).unwrap(), b"secret");
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 1);

        // Written over, a link is replaced, and what it pointed at stays.
        folder.write("pic.png", b"mine").unwrap();
        assert_eq!(folder.read("pic.png").unwrap(), b"mine");
        assert_eq!(std::fs::read(outside.join("key")).unwrap(), b"secret");
    }

    #[test]
    fn files_are_written_whole_and_deleted_only_as_they_were() {
        let dir = tempfile::tempdir().unwrap();
        let folder = Folder::new(dir.path());
        let at = folder.write("a/b/c.md", b"one").unwrap();
        assert_eq!(folder.stamp("a/b/c.md"), Some(at));
        assert_eq!(folder.read_up_to("a/b/c.md", 3).unwrap().unwrap(), b"one");
        assert_eq!(folder.read_up_to("a/b/c.md", 2).unwrap(), None);
        assert_eq!(
            std::fs::read_dir(dir.path().join("a/b")).unwrap().count(),
            1
        );
        folder
            .remove_unchanged("a/b/c.md", (at.0, at.1 + 1))
            .unwrap();
        assert!(folder.is_file("a/b/c.md"));
        folder.remove_unchanged("a/b/c.md", at).unwrap();
        assert!(!folder.is_file("a/b/c.md"));
    }

    #[test]
    fn windows_paths_are_not_names() {
        for part in ["..\\x", "\\\\host\\share", "a\\b", "", "..", "a\0b"] {
            assert!(!is_name(part, false) && !is_name(part, true), "{part}");
        }
        assert!(!is_name("C:", true) && !is_name("pic.png:hidden", true));
        assert!(is_name("10:30 photo.png", false) && is_name("pic.png", true));
    }
}
