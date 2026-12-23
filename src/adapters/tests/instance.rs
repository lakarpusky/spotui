use crate::adapters::paths::lock;

#[test]
fn only_one_spotui_runs_at_a_time() {
    let dir = std::env::temp_dir().join(format!("spotui-lock-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let first = lock(&dir).expect("nothing holds it");
    assert!(lock(&dir).is_err());
    drop(first);
    assert!(lock(&dir).is_ok(), "free once the first is gone");
    let _ = std::fs::remove_dir_all(&dir);
}
