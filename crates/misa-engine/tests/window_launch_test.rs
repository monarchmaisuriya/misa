//! The recorder starts the window itself and hands it the data key over a
//! pipe, so the window never reads the keychain. Its own test program,
//! because the key is set once per process.

use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

#[test]
fn the_window_is_started_with_the_key_on_its_input() {
    let key: misa_db::DataKey = std::array::from_fn(|i| (i * 7) as u8);
    assert!(misa_db::set_data_key(key));

    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    std::fs::create_dir(&out).unwrap();
    let app = dir.path().join(misa_core::WINDOW_HELPER_APP);
    // The path the keychain trusts, so the started program is the trusted one.
    let program = misa_core::window_program_in(&app);
    std::fs::create_dir_all(program.parent().unwrap()).unwrap();
    let script = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{0}/args'\necho $$ $(ps -o pgid= -p $$) > '{0}/group'\ncat > '{0}/input'\ntouch '{0}/done'\n",
        out.display()
    );
    std::fs::write(&program, script).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();

    let data_dir = dir.path().join("data");
    misa_engine::window_launch::start(&app, &data_dir, Some("notes")).unwrap();

    let started = Instant::now();
    while !out.join("done").exists() {
        assert!(started.elapsed() < Duration::from_secs(10), "the window program never finished");
        std::thread::sleep(Duration::from_millis(20));
    }
    let args = std::fs::read_to_string(out.join("args")).unwrap();
    let expected = format!("--data-dir\n{}\n--section\nnotes\n{}\n", data_dir.display(), misa_core::WINDOW_KEY_FROM_INPUT);
    assert_eq!(args, expected);
    assert_eq!(std::fs::read(out.join("input")).unwrap(), key.to_vec());
    // The window leads its own process group, so Ctrl-C aimed at Misa's terminal doesn't reach it.
    let group = std::fs::read_to_string(out.join("group")).unwrap();
    let ids: Vec<&str> = group.split_whitespace().collect();
    assert_eq!(ids.len(), 2, "{group:?}");
    assert_eq!(ids[0], ids[1], "the window shares a process group with Misa");
}
