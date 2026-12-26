//! Isolated process: the data key, once installed, cannot be cleared.
use misa_engine::{assist_provider::{providers, set_key, KEY_FILE}, data_unlock, seal_old_files};

#[tokio::test]
async fn credentials_alone_protect_recovery_and_are_never_decrypted_or_overwritten() {
    let data = tempfile::tempdir().unwrap();
    let dir = data.path();
    let path = dir.join(KEY_FILE);
    assert!(set_key(dir, "openai", "synthetic-example").is_err());
    assert!(!path.exists());
    let key = [19u8; 32];
    assert!(misa_db::set_data_key(key));
    for (id, value) in [("ollama", "secret"), ("unknown", "secret"), ("openai", "line\nbreak")] {
        assert!(set_key(dir, id, value).is_err());
        assert!(!path.exists());
    }
    set_key(dir, "openai", "synthetic-example").unwrap();
    let saved = std::fs::read(&path).unwrap();
    assert!(misa_db::sealed::is_sealed(&saved));
    assert!(data_unlock::encrypted_data_exists(dir));
    assert!(data_unlock::key_opens_data(dir, &key).await);
    assert!(!data_unlock::key_opens_data(dir, &[13; 32]).await);
    let report = seal_old_files::unseal_all_files(dir);
    assert_eq!((report.changed, report.failed), (0, 0));
    assert_eq!(std::fs::read(&path).unwrap(), saved);
    let list = providers(dir);
    assert!(list.iter().any(|p| p.id == "openai" && p.key_set));
    assert!(!list.iter().any(|p| p.id == "openai-live" && p.key_set));
    assert!(!serde_json::to_string(&list).unwrap().contains("synthetic-example"));
    set_key(dir, "openai", "").unwrap();
    assert!(!providers(dir).iter().any(|p| p.key_set));
    let valid_record = br#"{"version":1,"keys":{"openai":"plaintext-example"}}"#;
    for bad in [saved[..20].to_vec(), valid_record.to_vec(),
        misa_db::sealed::seal(&[13; 32], valid_record).unwrap(),
        misa_db::sealed::seal(&key, br#"{"version":2,"keys":{}}"#).unwrap(),
        misa_db::sealed::seal(&key, br#"{"version":1,"keys":{"demo":"invalid"}}"#).unwrap()] {
        std::fs::write(&path, &bad).unwrap();
        for value in ["replacement", ""] {
            assert!(set_key(dir, "openai", value).is_err());
            assert_eq!(std::fs::read(&path).unwrap(), bad);
        }
    }
    let other = tempfile::tempdir().unwrap();
    let link = other.path().join(KEY_FILE);
    std::os::unix::fs::symlink(&path, &link).unwrap();
    assert!(set_key(other.path(), "openai", "synthetic-example").is_err());
    assert!(link.is_symlink());
}
