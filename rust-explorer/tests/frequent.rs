//! Reads the real list of frequent folders. Changes nothing.
#![cfg(windows)]

use rust_explorer::frequent::win::frequent_folders;
use std::path::Path;

#[test]
fn frequent_folders_are_named_folders_that_exist() {
    for (name, path) in frequent_folders().unwrap() {
        assert!(!name.is_empty());
        assert!(Path::new(&path).is_dir());
    }
}
