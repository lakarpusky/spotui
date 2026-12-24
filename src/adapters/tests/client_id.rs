//! The user's Spotify app id, against a temp folder.

use std::path::PathBuf;

use crate::adapters::client_id::{find, save};

const ID: &str = "0123456789abcdef0123456789abcdef";

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("spotui-client-id-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn asked_until_valid_then_never_again_once_saved() {
    let dir = folder("asked");
    let mut typed = [String::new(), "not an id".into(), format!(" {ID} ")].into_iter();
    let first = find(&dir, None, || Ok(typed.next()), &mut Vec::new()).unwrap();
    assert!(first.new && first.id == ID);
    save(&dir, &first.id).unwrap();
    let next = find(&dir, None, || Ok(None), &mut Vec::new()).unwrap();
    assert!(!next.new && next.id == ID);
    let set = find(&dir, Some("other".into()), || Ok(None), &mut Vec::new()).unwrap();
    assert_eq!(set.id, "other", "the variable wins");
}

#[test]
fn a_damaged_file_asks_again_and_no_answer_is_an_error() {
    let dir = folder("damaged");
    save(&dir, "half an i").unwrap();
    assert!(find(&dir, None, || Ok(None), &mut Vec::new()).is_err());
}
