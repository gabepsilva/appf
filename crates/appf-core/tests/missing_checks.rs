use appf_core::config::missing_reader_check_warning;
use appf_core::local_file::missing_hard_link_check_warning;

#[test]
fn a_system_without_the_hard_link_check_is_named_in_a_warning() {
    let warning = missing_hard_link_check_warning(false).expect("a warning");

    assert!(warning.contains("second name (hard link)"), "{warning}");
    assert!(warning.contains("files are your own"), "{warning}");
}

#[test]
fn a_system_without_the_reader_check_is_named_in_a_warning_of_one_line() {
    let warning = missing_reader_check_warning(false).expect("a warning");

    assert!(
        warning.contains("who can read the credentials file"),
        "{warning}"
    );
    assert!(warning.contains("own user profile folder"), "{warning}");
    assert!(!warning.contains('\n'), "{warning}");
}

#[test]
fn a_check_that_runs_gives_no_warning() {
    assert_eq!(missing_hard_link_check_warning(true), None);
    assert_eq!(missing_reader_check_warning(true), None);
}

#[cfg(unix)]
#[test]
fn unix_makes_both_checks() {
    use appf_core::config::CHECKS_WHO_CAN_READ;
    use appf_core::local_file::CHECKS_HARD_LINKS;

    assert_eq!(missing_hard_link_check_warning(CHECKS_HARD_LINKS), None);
    assert_eq!(missing_reader_check_warning(CHECKS_WHO_CAN_READ), None);
}
