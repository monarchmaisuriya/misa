//! Loads the data key from the login keychain at a program's start and hands
//! it to the database layer, which applies it to every open.

use std::path::Path;

/// For the recorder: creates the key on first run, and refuses to make a new
/// one when encrypted data already exists without it.
pub fn unlock_for_recording(base_dir: &Path) -> anyhow::Result<()> {
    let key = misa_secrets::data_key::load_or_create(&keychain()?, encrypted_data_exists(base_dir))?;
    set(key, base_dir)?;
    // Plain frames left by an export that crashed are removed at start.
    misa_db::sealed::remove_abandoned_work(&base_dir.join("tmp"));
    Ok(())
}

/// True when the data folder holds an encrypted database or any sealed file.
/// Either one means a key exists somewhere, so a new one must not be made.
pub fn encrypted_data_exists(base_dir: &Path) -> bool {
    has_encrypted_database(base_dir) || crate::seal_old_files::first_sealed_file(base_dir).is_some()
}

/// An empty database file holds nothing and opens with any key.
fn has_encrypted_database(base_dir: &Path) -> bool {
    let database = base_dir.join("db.sqlite");
    std::fs::metadata(&database).is_ok_and(|m| m.len() > 0) && !misa_db::is_plain_database(&database)
}

/// True when `key` opens the encrypted database, or, when there is none, the
/// first sealed file. With neither, there is nothing to check the key against.
pub async fn key_opens_data(base_dir: &Path, key: &misa_db::DataKey) -> bool {
    if has_encrypted_database(base_dir) {
        return misa_db::key_opens_database(&base_dir.join("db.sqlite"), key).await;
    }
    let Some(sealed) = crate::seal_old_files::first_sealed_file(base_dir) else { return false };
    std::fs::read(sealed).is_ok_and(|bytes| misa_db::sealed::unseal(key, &bytes).is_ok())
}

/// For programs that only read: uses the key if one exists. Without one,
/// plain files still open and an encrypted one fails to open.
pub fn unlock_for_reading(base_dir: &Path) -> anyhow::Result<()> {
    match misa_secrets::data_key::load(&keychain()?)? {
        Some(key) => set(key, base_dir),
        None => Ok(()),
    }
}

fn keychain() -> anyhow::Result<misa_secrets::data_key::LoginKeychain> {
    Ok(misa_secrets::data_key::LoginKeychain::for_this_app()?)
}

/// Encrypted media is decrypted for ffmpeg into unnamed files inside
/// `<base_dir>/tmp`, so plain content never gets a name on disk.
fn set(key: misa_db::DataKey, base_dir: &Path) -> anyhow::Result<()> {
    anyhow::ensure!(misa_db::set_data_key(key), "a different data key was already in use");
    misa_db::sealed::set_work_dir(base_dir.join("tmp"));
    Ok(())
}
