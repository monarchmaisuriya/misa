//! A recorder that holds no data key refuses to start a window again for a
//! window that asked, so the two can't keep starting each other. Its own
//! test program, because the key is set once per process and must stay unset.

#[test]
fn a_recorder_without_a_key_refuses_to_start_a_window_again() {
    assert!(!misa_db::has_data_key());
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join(misa_core::WINDOW_HELPER_APP);
    let refused = misa_engine::window_launch::open(&app, dir.path(), None, Some(41));
    assert_eq!(refused, Err("Misa holds no data key to hand to the window".to_string()));
}
