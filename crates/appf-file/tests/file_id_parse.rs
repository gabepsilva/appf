use std::path::PathBuf;

use appf_file::{Cmd, FileCmd};
use clap::Parser;

#[derive(Debug, Parser)]
struct Cli {
    #[arg(long, global = true)]
    json: bool,
    #[arg(short = 'w', long, global = true)]
    workspace: Option<String>,
    #[command(subcommand)]
    cmd: Cmd,
}

const URL: &str = "https://h.example/api/file_storage/w/v1/blob/d/f";

fn parse(args: &[&str]) -> Result<Cli, String> {
    let line = ["appf", "file"].iter().chain(args).copied();
    Cli::try_parse_from(line).map_err(|error| error.to_string())
}

fn file_id_of(cli: Cli) -> Option<String> {
    let Cmd::File { cmd } = cli.cmd;
    match cmd {
        FileCmd::Url { file_id, .. }
        | FileCmd::Info { file_id, .. }
        | FileCmd::Rm { file_id, .. } => Some(file_id),
        FileCmd::Download { file_id, .. } => file_id,
        other => panic!("{other:?}"),
    }
}

fn commands_with(file_id: &str) -> [Vec<&str>; 4] {
    [
        vec!["url", "PAGE", file_id],
        vec!["info", "PAGE", file_id],
        vec!["download", "PAGE", file_id, "-o", "out"],
        vec!["rm", "PAGE", file_id, "--yes"],
    ]
}

#[test]
fn a_stored_file_id_that_starts_like_an_option_needs_no_two_hyphens() {
    let hash_rest = "Zx9_qR2-mNbVcXsDfGhJkLpOiUyTrEwQaSdFgHjKl";
    for start in [
        "-h", "-o", "-w", "-ho", "-ow", "-V", "--", "-_", "--yes", "--json",
    ] {
        for ending in ["=.pdf", "=.", "="] {
            let file_id = format!("{start}{hash_rest}{ending}");
            for args in commands_with(&file_id) {
                let parsed = parse(&args).unwrap_or_else(|error| panic!("{args:?}: {error}"));

                assert_eq!(
                    file_id_of(parsed).as_deref(),
                    Some(file_id.as_str()),
                    "{args:?}"
                );
            }
        }
    }
}

#[test]
fn an_option_joined_to_its_value_is_never_taken_for_the_file_id() {
    for option in [
        "-oout.pdf",
        "-o=out.pdf",
        "-oreport",
        "-wOther",
        "-w=Other",
        "-wMy.Team",
    ] {
        for args in commands_with(option) {
            let error = parse(&args).unwrap_err();

            assert!(
                error.contains("where the file id belongs"),
                "{args:?}: {error}"
            );
        }
    }
}

#[test]
fn an_option_joined_to_its_value_before_the_file_id_is_explained() {
    for args in [
        &["download", "PAGE", "-oout.pdf", "abc=.pdf"][..],
        &["download", URL, "-oout.pdf"],
        &["download", URL, "-wOther", "-o", "out"],
        &["download", "PAGE", "-wOther", "abc=.pdf", "-o", "out"],
        &["rm", "PAGE", "-wOther", "abc=.pdf", "--yes"],
        &["rm", "PAGE", "--yes", "-wOther"],
        &["info", "PAGE", "-wOther", "abc=.pdf"],
        &["url", "PAGE", "-wOther", "abc=.pdf"],
    ] {
        let error = parse(args).unwrap_err();

        assert!(
            error.contains("where the file id belongs"),
            "{args:?}: {error}"
        );
        assert!(error.contains("with a space"), "{args:?}: {error}");
    }
}

#[test]
fn the_output_option_is_read_in_every_place_it_can_stand() {
    for args in [
        &["download", "-o", "out.pdf", "PAGE", "abc=.pdf"][..],
        &["download", "-oout.pdf", "PAGE", "abc=.pdf"],
        &["download", "PAGE", "-o", "out.pdf", "abc=.pdf"],
        &["download", "PAGE", "--output=out.pdf", "abc=.pdf"],
        &["download", "PAGE", "abc=.pdf", "-o", "out.pdf"],
        &["download", "PAGE", "abc=.pdf", "-oout.pdf"],
    ] {
        let Cmd::File { cmd } = parse(args).unwrap().cmd;
        match cmd {
            FileCmd::Download {
                file_id, output, ..
            } => {
                assert_eq!(file_id.as_deref(), Some("abc=.pdf"), "{args:?}");
                assert_eq!(output, PathBuf::from("out.pdf"), "{args:?}");
            }
            other => panic!("{args:?} gave {other:?}"),
        }
    }
}

#[test]
fn the_workspace_and_json_options_are_still_read_as_options() {
    for args in [
        &["rm", "-w", "Other", "PAGE", "abc=.pdf", "--yes", "--json"][..],
        &["rm", "-wOther", "--json", "PAGE", "abc=.pdf", "--yes"],
        &["rm", "PAGE", "-w", "Other", "--json", "--yes", "abc=.pdf"],
        &["rm", "PAGE", "abc=.pdf", "-wOther", "--json", "--yes"],
        &[
            "rm",
            "PAGE",
            "--json",
            "abc=.pdf",
            "--yes",
            "--workspace=Other",
        ],
    ] {
        let cli = parse(args).unwrap();

        assert_eq!(cli.workspace.as_deref(), Some("Other"), "{args:?}");
        assert!(cli.json, "{args:?}");
        assert_eq!(file_id_of(cli).as_deref(), Some("abc=.pdf"), "{args:?}");
    }
}

#[test]
fn a_second_file_id_is_refused() {
    for args in [
        &["url", "PAGE", "a=.", "b=."][..],
        &["info", "PAGE", "a=.", "b=."],
        &["download", "PAGE", "a=.", "b=.", "-o", "out"],
        &["rm", "PAGE", "a=.", "b=.", "--yes"],
        &["rm", "PAGE", "a=.", "--yes", "--", "b=."],
    ] {
        let error = parse(args).unwrap_err();

        assert!(error.contains("one file id"), "{args:?}: {error}");
    }
}

#[test]
fn the_documents_show_a_file_id_as_the_server_makes_it_with_a_bare_dot_at_the_end() {
    let commands = include_str!("../COMMANDS.md");
    let skill = include_str!("../../../skills/appf/files.md");
    assert!(commands.contains("ends with a bare dot"), "{commands}");
    for document in [commands, skill] {
        assert!(document.contains("abc123=."), "{document}");
        assert!(!document.contains("abc123=.pdf"), "{document}");
    }
}

#[test]
fn the_help_shows_a_file_id_as_the_server_makes_it_with_a_bare_dot_at_the_end() {
    for command in ["url", "info", "download", "rm"] {
        let help = parse(&[command, "--help"]).expect_err("the help");
        assert!(help.contains("`abc=` finds `abc=.`"), "{help}");
        assert!(!help.contains("abc=.pdf"), "{help}");
    }
}
