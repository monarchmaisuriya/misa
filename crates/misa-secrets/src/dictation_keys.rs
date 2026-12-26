//! No credentials in dictation preferences, command arguments or UI status.
use security_framework::passwords::{delete_generic_password, get_generic_password, set_generic_password};

const SERVICE: &str = "com.misa.app.dictation";

fn check(key: &str) -> Result<(), String> {
    if key.is_empty() || key.len() > 8192 || !key.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("Enter the API key without spaces or line breaks.".into());
    }
    Ok(())
}

pub fn save(provider: &str, key: &str) -> Result<(), String> {
    check(key)?;
    set_generic_password(SERVICE, provider, key.as_bytes())
        .map_err(|_| "Could not save the API key. Check Keychain access.".into())
}

pub fn forget(provider: &str) -> Result<(), String> {
    delete_generic_password(SERVICE, provider)
        .map_err(|_| "Could not remove the API key. Check the saved key and Keychain access.".into())
}

pub fn load(provider: &str) -> Result<String, String> {
    let bytes = get_generic_password(SERVICE, provider)
        .map_err(|_| format!("Save a {provider} API key in dictation settings and allow Keychain access"))?;
    let key = String::from_utf8(bytes).map_err(|_| "Replace the invalid API key in dictation settings")?;
    check(&key)?;
    Ok(key)
}

#[cfg(test)]
#[test]
fn invalid_keys_are_rejected_before_accessing_keychain() {
    assert!(save("synthetic", "").is_err());
    assert!(save("synthetic", "first\nsecond").is_err());
    assert!(save("synthetic", &"a".repeat(8193)).is_err());
}
