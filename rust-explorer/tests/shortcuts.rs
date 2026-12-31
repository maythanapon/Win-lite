#![cfg(windows)]

use rust_explorer::transfer::{create_shortcuts, shortcut_target};
use std::path::Path;

#[test]
fn shortcuts_point_to_the_originals_and_never_replace_a_file() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("shortcuts ไทย");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("dest")).unwrap();
    let file = dir.join("one.txt").to_string_lossy().into_owned();
    std::fs::write(&file, "x").unwrap();
    let dest = dir.join("dest").to_string_lossy().into_owned();

    let (first, _) = create_shortcuts(&dest, &[file.clone(), dest.clone()]);
    let (again, problem) = create_shortcuts(&dest, &[file.clone()]);
    assert_eq!(problem, None);

    let names = |paths: &[String]| -> Vec<String> {
        paths.iter().map(|p| p.rsplit('\\').next().unwrap().to_string()).collect()
    };
    assert_eq!(names(&first), ["one.txt - Shortcut.lnk", "dest - Shortcut.lnk"]);
    assert_eq!(names(&again), ["one.txt - Shortcut (2).lnk"]);
    assert_eq!(shortcut_target(&first[0]), Some(file.clone()));
    assert_eq!(shortcut_target(&first[1]), Some(dest));
    assert_eq!(shortcut_target(&again[0]), Some(file));
}

#[test]
fn shortcuts_made_before_a_problem_are_reported_too() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("shortcuts partly");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // There is no room left in the longest name for " - Shortcut.lnk".
    let sources = ["short".to_string(), "x".repeat(250)].map(|name| format!(r"\\?\{}\{name}", dir.display()));
    for source in &sources {
        std::fs::write(source, "x").unwrap();
    }
    let (made, problem) = create_shortcuts(&dir.to_string_lossy(), &sources);
    assert_eq!(made.len(), 1);
    assert!(problem.unwrap().contains("Cannot create a shortcut"));
}
