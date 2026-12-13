use std::fs::File;
use std::io::Read as _;
use std::path::Path;

pub const CHECKS_HARD_LINKS: bool = cfg!(unix);

pub fn missing_hard_link_check_warning(checked: bool) -> Option<&'static str> {
    (!checked).then_some(
        "this system has no check for files with a second name (hard link); import only a \
         folder whose files are your own",
    )
}

#[derive(Debug)]
pub enum Refused {
    Unreadable(std::io::Error),
    SymbolicLink,
    NotARegularFile,
    HardLinked,
    OutsideFolder,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::Unreadable(error) => write!(f, "{error}"),
            Refused::SymbolicLink => f.write_str("it is a symbolic link"),
            Refused::NotARegularFile => f.write_str("it is not a regular file"),
            Refused::HardLinked => f.write_str(
                "it has more than one hard link, so it may be a second name of a file kept \
                 elsewhere; make a plain copy of it first",
            ),
            Refused::OutsideFolder => {
                f.write_str("it is outside the import folder, or was replaced while it was read")
            }
        }
    }
}

impl Refused {
    pub fn is_read_failure(&self) -> bool {
        matches!(self, Refused::Unreadable(_))
    }
}

#[cfg(unix)]
fn open_for_reading(path: &Path, follow_last_link: bool) -> std::io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt as _;
    let no_follow = if follow_last_link {
        0
    } else {
        libc::O_NOFOLLOW
    };
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | no_follow)
        .open(path)
}

#[cfg(not(unix))]
fn open_for_reading(path: &Path, _follow_last_link: bool) -> std::io::Result<File> {
    File::open(path)
}

fn is_symbolic_link(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|found| found.file_type().is_symlink())
}

fn open_regular_file(path: &Path, follow_last_link: bool) -> Result<File, Refused> {
    if !follow_last_link && is_symbolic_link(path) {
        return Err(Refused::SymbolicLink);
    }
    let file = open_for_reading(path, follow_last_link).map_err(|error| {
        if !follow_last_link && is_symbolic_link(path) {
            Refused::SymbolicLink
        } else if path.is_dir() {
            Refused::NotARegularFile
        } else {
            Refused::Unreadable(error)
        }
    })?;
    let opened = file.metadata().map_err(Refused::Unreadable)?;
    if !opened.is_file() {
        return Err(Refused::NotARegularFile);
    }
    Ok(file)
}

#[cfg(unix)]
fn refuse_a_second_name(file: &File) -> Result<(), Refused> {
    use std::os::unix::fs::MetadataExt as _;
    let opened = file.metadata().map_err(Refused::Unreadable)?;
    if opened.nlink() > 1 {
        return Err(Refused::HardLinked);
    }
    Ok(())
}

#[cfg(not(unix))]
fn refuse_a_second_name(_file: &File) -> Result<(), Refused> {
    Ok(())
}

#[cfg(unix)]
fn is_the_open_file(file: &File, path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    match (file.metadata(), std::fs::metadata(path)) {
        (Ok(opened), Ok(found)) => (opened.dev(), opened.ino()) == (found.dev(), found.ino()),
        _ => false,
    }
}

#[cfg(not(unix))]
fn is_the_open_file(_file: &File, path: &Path) -> bool {
    path.is_file()
}

fn refuse_outside(file: &File, path: &Path, folder: &Path) -> Result<(), Refused> {
    let folder = std::fs::canonicalize(folder).map_err(|_| Refused::OutsideFolder)?;
    let resolved = std::fs::canonicalize(path).map_err(|_| Refused::OutsideFolder)?;
    if resolved.starts_with(&folder) && is_the_open_file(file, &resolved) {
        Ok(())
    } else {
        Err(Refused::OutsideFolder)
    }
}

fn read_all(mut file: File) -> Result<Vec<u8>, Refused> {
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(Refused::Unreadable)?;
    Ok(bytes)
}

pub fn read_regular_file(path: &Path) -> Result<Vec<u8>, Refused> {
    read_all(open_regular_file(path, true)?)
}

fn open_untrusted_file(path: &Path, folder: Option<&Path>) -> Result<File, Refused> {
    let file = open_regular_file(path, false)?;
    refuse_a_second_name(&file)?;
    if let Some(folder) = folder {
        refuse_outside(&file, path, folder)?;
    }
    Ok(file)
}

pub fn check_untrusted_file(path: &Path, folder: Option<&Path>) -> Result<(), Refused> {
    open_untrusted_file(path, folder).map(drop)
}

pub fn read_untrusted_file(path: &Path, folder: Option<&Path>) -> Result<Vec<u8>, Refused> {
    read_all(open_untrusted_file(path, folder)?)
}
