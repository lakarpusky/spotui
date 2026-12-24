//! The saved logins, against keyring's in-memory store. Never the real keychain.

use std::path::PathBuf;

use keyring::mock::MockCredential;
use keyring::Entry;

use crate::adapters::vault::{system_entry, Vault};

fn old_files(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("spotui-vault-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("librespot")).unwrap();
    std::fs::write(dir.join("web.json"), r#"{"refresh_token":"old","scopes":["a","b"]}"#).unwrap();
    let streaming = r#"{"username":"me","auth_type":1,"auth_data":"AAEC"}"#;
    std::fs::write(dir.join("librespot/credentials.json"), streaming).unwrap();
    dir
}

#[test]
fn the_system_keychain_is_a_real_one() {
    let entry = system_entry().unwrap();
    let test_store = entry.get_credential().downcast_ref::<MockCredential>().is_some();
    assert!(!test_store, "keyring was built without this system's feature, so it keeps nothing");
}

#[test]
fn logins_in_files_move_into_the_keychain() {
    let dir = old_files("move");
    let vault = Vault::open(Some(Entry::new_with_credential(Box::new(MockCredential::default()))), &dir);
    assert_eq!(vault.refresh_token(&["a"]).as_deref(), Some("old"));
    assert_eq!(vault.refresh_token(&["a", "new"]), None, "a new scope needs a new login");
    assert_eq!(vault.streaming().map(|c| c.auth_data), Some(vec![0, 1, 2]));
    assert!(!dir.join("web.json").exists() && !dir.join("librespot").exists(), "no copy stays in plain text");
}

#[test]
fn logging_out_leaves_no_login_behind() {
    let dir = old_files("logout");
    let vault = Vault::open(Some(Entry::new_with_credential(Box::new(MockCredential::default()))), &dir);
    assert_eq!(vault.forget(&dir), Ok(()));
    assert_eq!(vault.holds_another(""), None, "nothing in the keychain to read");
    assert!(vault.refresh_token(&[]).is_none() && vault.streaming().is_none());

    // A login that never reached a keychain is still in its file.
    let dir = old_files("logout-files");
    assert_eq!(Vault::open(None, &dir).forget(&dir), Ok(()));
    assert!(!dir.join("web.json").exists() && !dir.join("librespot/credentials.json").exists());
}

#[test]
fn with_no_keychain_the_old_files_stay_and_still_log_in() {
    let dir = old_files("none");
    let vault = Vault::open(None, &dir);
    assert_eq!(vault.refresh_token(&["a"]).as_deref(), Some("old"));
    assert!(vault.streaming().is_some());
    assert!(dir.join("web.json").exists() && dir.join("librespot/credentials.json").exists());
}
