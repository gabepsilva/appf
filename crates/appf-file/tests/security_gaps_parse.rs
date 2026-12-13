use std::path::PathBuf;

use appf_file::{Cmd, FileCmd};
use clap::Parser;

#[derive(Debug, Parser)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

fn parse(args: &[&str]) -> Result<FileCmd, String> {
    let line = ["appf", "file"].iter().chain(args).copied();
    match Cli::try_parse_from(line) {
        Ok(Cli {
            cmd: Cmd::File { cmd },
        }) => Ok(cmd),
        Err(error) => Err(error.to_string()),
    }
}

fn download(args: &[&str]) -> (String, Option<String>, PathBuf, bool) {
    match parse(args) {
        Ok(FileCmd::Download {
            path,
            file_id,
            output,
            force,
            ..
        }) => (path, file_id, output, force),
        other => panic!("{args:?} gave {other:?}"),
    }
}

#[test]
fn download_takes_a_file_id_that_starts_with_a_hyphen() {
    let (path, file_id, output, force) =
        download(&["download", "PAGE", "-ignH=.", "-o", "out.txt"]);

    assert_eq!(path, "PAGE");
    assert_eq!(file_id.as_deref(), Some("-ignH=."));
    assert_eq!(output, PathBuf::from("out.txt"));
    assert!(!force);
}

#[test]
fn download_takes_a_file_id_that_starts_with_a_hyphen_after_the_options() {
    let (_, file_id, output, force) =
        download(&["download", "PAGE", "--force", "-o", "out.txt", "-ignH=."]);

    assert_eq!(file_id.as_deref(), Some("-ignH=."));
    assert_eq!(output, PathBuf::from("out.txt"));
    assert!(force);
}

#[test]
fn download_of_a_full_url_still_reads_the_output_option_as_an_option() {
    let url = "https://h.example/api/file_storage/w/v1/blob/d/f";

    let (path, file_id, output, _) = download(&["download", url, "-o", "out.txt"]);

    assert_eq!(path, url);
    assert_eq!(file_id, None);
    assert_eq!(output, PathBuf::from("out.txt"));
}

#[test]
fn a_file_id_that_looks_like_an_option_is_taken_after_two_hyphens() {
    let (_, file_id, output, force) =
        download(&["download", "PAGE", "-o", "out.txt", "--", "--force"]);

    assert_eq!(file_id.as_deref(), Some("--force"));
    assert_eq!(output, PathBuf::from("out.txt"));
    assert!(!force);
}

#[test]
fn rm_takes_a_file_id_that_starts_with_a_hyphen_and_still_reads_yes_as_the_option() {
    for args in [
        &["rm", "PAGE", "-ignH=.", "--yes"][..],
        &["rm", "PAGE", "--yes", "-ignH=."],
    ] {
        match parse(args) {
            Ok(FileCmd::Rm {
                path, file_id, yes, ..
            }) => {
                assert_eq!(path, "PAGE");
                assert_eq!(file_id, "-ignH=.");
                assert!(yes, "{args:?}");
            }
            other => panic!("{args:?} gave {other:?}"),
        }
    }
}

#[test]
fn rm_without_a_file_id_does_not_take_yes_for_the_file_id() {
    let error = parse(&["rm", "PAGE", "--yes"]).unwrap_err();

    assert!(error.contains("<FILE_ID>"), "{error}");
}

#[test]
fn info_and_url_take_a_file_id_that_starts_with_a_hyphen() {
    match parse(&["info", "PAGE", "-ignH=."]) {
        Ok(FileCmd::Info { file_id, .. }) => assert_eq!(file_id, "-ignH=."),
        other => panic!("{other:?}"),
    }
    match parse(&["url", "PAGE", "-ignH=."]) {
        Ok(FileCmd::Url { file_id, .. }) => assert_eq!(file_id, "-ignH=."),
        other => panic!("{other:?}"),
    }
}

#[test]
fn ls_takes_one_page() {
    match parse(&["ls", "General/Notes"]) {
        Ok(FileCmd::Ls { path }) => assert_eq!(path, "General/Notes"),
        other => panic!("{other:?}"),
    }
}
