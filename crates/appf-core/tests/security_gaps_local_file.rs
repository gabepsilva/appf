use std::path::PathBuf;

use appf_core::local_file::{
    check_untrusted_file, read_regular_file, read_untrusted_file, Refused,
};

struct Sandbox {
    _dir: tempfile::TempDir,
    home: PathBuf,
    folder: PathBuf,
}

fn sandbox() -> Sandbox {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap().join("home");
    let folder = home.join("import");
    std::fs::create_dir_all(folder.join("img")).unwrap();
    std::fs::write(home.join("private.txt"), "private text").unwrap();
    std::fs::write(folder.join("page.md"), "page text").unwrap();
    std::fs::write(folder.join("img/a.png"), "image bytes").unwrap();
    Sandbox {
        _dir: dir,
        home,
        folder,
    }
}

#[cfg(unix)]
fn within_the_limit<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(work());
    });
    receiver
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("the read must end within ten seconds")
}

#[cfg(unix)]
fn named_pipe(path: &std::path::Path) {
    let made = std::process::Command::new("mkfifo")
        .arg(path)
        .status()
        .unwrap();
    assert!(made.success());
}

#[test]
fn a_plain_file_inside_the_folder_is_read() {
    let sandbox = sandbox();

    let page = read_untrusted_file(&sandbox.folder.join("page.md"), Some(&sandbox.folder));
    let image = read_untrusted_file(&sandbox.folder.join("img/a.png"), Some(&sandbox.folder));

    assert_eq!(page.unwrap(), b"page text");
    assert_eq!(image.unwrap(), b"image bytes");
    assert!(check_untrusted_file(&sandbox.folder.join("page.md"), Some(&sandbox.folder)).is_ok());
}

#[test]
fn a_plain_file_is_read_when_no_folder_is_given() {
    let sandbox = sandbox();

    let page = read_untrusted_file(&sandbox.folder.join("page.md"), None);

    assert_eq!(page.unwrap(), b"page text");
}

#[test]
fn a_missing_file_is_a_read_failure_and_not_a_refusal() {
    let sandbox = sandbox();

    let refused =
        read_untrusted_file(&sandbox.folder.join("gone.md"), Some(&sandbox.folder)).unwrap_err();

    assert!(matches!(refused, Refused::Unreadable(_)), "{refused:?}");
    assert!(refused.is_read_failure());
}

#[test]
fn a_directory_is_refused_as_not_a_regular_file() {
    let sandbox = sandbox();

    let untrusted = read_untrusted_file(&sandbox.folder.join("img"), Some(&sandbox.folder));
    let named = read_regular_file(&sandbox.folder.join("img"));

    assert!(
        matches!(untrusted, Err(Refused::NotARegularFile)),
        "{untrusted:?}"
    );
    assert!(matches!(named, Err(Refused::NotARegularFile)), "{named:?}");
}

#[cfg(unix)]
#[test]
fn a_symbolic_link_is_refused_even_when_it_points_inside_the_folder() {
    let sandbox = sandbox();
    let inside = sandbox.folder.join("inside.md");
    let outside = sandbox.folder.join("outside.md");
    std::os::unix::fs::symlink(sandbox.folder.join("page.md"), &inside).unwrap();
    std::os::unix::fs::symlink(sandbox.home.join("private.txt"), &outside).unwrap();

    for link in [inside, outside] {
        let refused = read_untrusted_file(&link, Some(&sandbox.folder)).unwrap_err();
        assert!(matches!(refused, Refused::SymbolicLink), "{refused:?}");
        assert!(!refused.is_read_failure());
    }
}

#[cfg(unix)]
#[test]
fn a_second_name_of_a_file_outside_the_folder_is_refused() {
    let sandbox = sandbox();
    let second_name = sandbox.folder.join("copy.md");
    std::fs::hard_link(sandbox.home.join("private.txt"), &second_name).unwrap();

    let read = read_untrusted_file(&second_name, Some(&sandbox.folder));
    let check = check_untrusted_file(&second_name, Some(&sandbox.folder));
    let without_folder = read_untrusted_file(&second_name, None);

    assert!(matches!(read, Err(Refused::HardLinked)), "{read:?}");
    assert!(matches!(check, Err(Refused::HardLinked)), "{check:?}");
    assert!(
        matches!(without_folder, Err(Refused::HardLinked)),
        "{without_folder:?}"
    );
}

#[cfg(unix)]
#[test]
fn a_file_reached_through_a_linked_directory_that_leaves_the_folder_is_refused() {
    let sandbox = sandbox();
    std::os::unix::fs::symlink(&sandbox.home, sandbox.folder.join("up")).unwrap();

    let read = read_untrusted_file(
        &sandbox.folder.join("up/private.txt"),
        Some(&sandbox.folder),
    );

    assert!(matches!(read, Err(Refused::OutsideFolder)), "{read:?}");
}

#[cfg(unix)]
#[test]
fn a_file_reached_through_a_linked_directory_that_stays_in_the_folder_is_read() {
    let sandbox = sandbox();
    std::os::unix::fs::symlink(sandbox.folder.join("img"), sandbox.folder.join("pictures"))
        .unwrap();

    let read = read_untrusted_file(
        &sandbox.folder.join("pictures/a.png"),
        Some(&sandbox.folder),
    );

    assert_eq!(read.unwrap(), b"image bytes");
}

#[test]
fn a_file_outside_the_folder_is_refused() {
    let sandbox = sandbox();

    let read = read_untrusted_file(&sandbox.home.join("private.txt"), Some(&sandbox.folder));

    assert!(matches!(read, Err(Refused::OutsideFolder)), "{read:?}");
}

#[cfg(unix)]
#[test]
fn a_named_pipe_is_refused_at_once_without_waiting_for_a_writer() {
    let sandbox = sandbox();
    let pipe = sandbox.folder.join("pipe.md");
    named_pipe(&pipe);
    let folder = sandbox.folder.clone();
    let (first, second) = (pipe.clone(), pipe);

    let untrusted = within_the_limit(move || read_untrusted_file(&first, Some(&folder)));
    let named = within_the_limit(move || read_regular_file(&second));

    assert!(
        matches!(untrusted, Err(Refused::NotARegularFile)),
        "{untrusted:?}"
    );
    assert!(matches!(named, Err(Refused::NotARegularFile)), "{named:?}");
}

#[cfg(unix)]
#[test]
fn a_file_the_user_named_is_read_through_a_symbolic_link_and_with_a_second_name() {
    let sandbox = sandbox();
    let link = sandbox.folder.join("link.txt");
    let second_name = sandbox.folder.join("second.txt");
    std::os::unix::fs::symlink(sandbox.home.join("private.txt"), &link).unwrap();
    std::fs::hard_link(sandbox.home.join("private.txt"), &second_name).unwrap();

    assert_eq!(read_regular_file(&link).unwrap(), b"private text");
    assert_eq!(read_regular_file(&second_name).unwrap(), b"private text");
}

#[test]
fn each_refusal_says_in_plain_words_what_was_wrong() {
    assert_eq!(Refused::SymbolicLink.to_string(), "it is a symbolic link");
    assert_eq!(
        Refused::NotARegularFile.to_string(),
        "it is not a regular file"
    );
    assert!(Refused::HardLinked
        .to_string()
        .contains("more than one hard link"));
    assert!(Refused::OutsideFolder
        .to_string()
        .contains("outside the import folder"));
}
