use std::ffi::OsString;

use clap::{Arg, Command};

pub fn with_the_options_before_a_list(mut root: Command, args: Vec<OsString>) -> Vec<OsString> {
    root.build();
    let (command, start) = named_command(&root, &args);
    if !command.get_positionals().any(takes_any_dashed_values) {
        return args;
    }
    let end = args[start..]
        .iter()
        .position(|arg| arg == "--")
        .map_or(args.len(), |at| start + at);
    let mut options = Vec::new();
    let mut values = Vec::new();
    let mut at = start;
    while at < end {
        let length = option_length(command, &args[at]);
        let next = at + length.unwrap_or(1);
        let its_value_is_missing = next > end;
        if its_value_is_missing {
            return [&args[..start], &options, &args[at..=at]].concat();
        }
        let kind = match length {
            Some(_) => &mut options,
            None => &mut values,
        };
        kind.extend_from_slice(&args[at..next]);
        at = next;
    }
    let (separator, after) = args[end..].split_at(1.min(args.len() - end));
    [&args[..start], &options, separator, &values, after].concat()
}

fn named_command<'c>(root: &'c Command, args: &[OsString]) -> (&'c Command, usize) {
    let mut command = root;
    let mut start = 1.min(args.len());
    let mut at = start;
    while let Some(arg) = args.get(at) {
        if let Some(length) = option_length(command, arg) {
            at += length;
        } else if let Some(sub) = command.find_subcommand(arg) {
            command = sub;
            at += 1;
            start = at;
        } else {
            break;
        }
    }
    (command, start)
}

fn takes_any_dashed_values(arg: &Arg) -> bool {
    arg.is_allow_hyphen_values_set() && arg.get_num_args().is_some_and(|n| n.max_values() > 1)
}

fn option_length(command: &Command, arg: &OsString) -> Option<usize> {
    let arg = arg.to_str()?;
    let (name, joined) = match arg.split_once('=') {
        Some((name, _)) => (name, true),
        None => (arg, false),
    };
    let option = command.get_arguments().find(|option| {
        let long = option.get_long().map(|long| format!("--{long}"));
        let short = option.get_short().map(|short| format!("-{short}"));
        long.as_deref() == Some(name) || short.as_deref() == Some(name)
    })?;
    let value_follows = option.get_action().takes_values() && !joined;
    Some(if value_follows { 2 } else { 1 })
}
