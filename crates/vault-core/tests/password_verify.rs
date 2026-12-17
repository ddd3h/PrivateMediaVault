use std::fs;
use vault_core::Library;

#[test]
fn verifies_container_password_without_mutating_library() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.pmvault");
    let lib = Library::create_container(&path, "correct-horse").unwrap();
    assert!(lib.verify_password("correct-horse").unwrap());
    assert!(!lib.verify_password("wrong-password").unwrap());

    // The library is still usable and still opens with the original password.
    let reopened = Library::open_container(&path, "correct-horse").unwrap();
    assert!(reopened.verify_password("correct-horse").unwrap());
    assert!(!reopened.verify_password("wrong-password").unwrap());
}

#[test]
fn verifies_vault_password_without_mutating_library() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("vault");
    let lib = Library::create_vault(&root, "correct-horse").unwrap();
    assert!(lib.verify_password("correct-horse").unwrap());
    assert!(!lib.verify_password("wrong-password").unwrap());

    let reopened = Library::open_vault(&root, "correct-horse").unwrap();
    assert!(reopened.verify_password("correct-horse").unwrap());
    assert!(!reopened.verify_password("wrong-password").unwrap());
}

#[test]
fn plain_folder_library_has_no_password() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("plain");
    let lib = Library::create_plain(&root).unwrap();
    assert!(!lib.verify_password("anything").unwrap());
    assert!(!lib.verify_password("").unwrap());
    assert!(fs::read_dir(&root).is_ok());
}
