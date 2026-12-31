use rust_explorer::model::folder_argument;

#[test]
fn a_drive_from_windows_opens_its_root() {
    // `"C:\"` on a command line is parsed to `C:"`; a bare `C:` means the current folder there.
    assert_eq!(folder_argument("C:\"").as_deref(), Some("C:\\"));
    assert_eq!(folder_argument("C:\\").as_deref(), Some("C:\\"));
}

#[test]
fn folders_and_shell_items_are_kept_as_given() {
    for path in [r"C:\งาน\a b", r"\\server\share", "::{26EE0668-A00A-44D7-9371-BEB064C98683}"] {
        assert_eq!(folder_argument(path).as_deref(), Some(path));
    }
    assert_eq!(folder_argument(" "), None);
}
