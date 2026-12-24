//! The key that encrypts Misa's recorded data on disk.
//!
//! The key lives in the login keychain as a generic password (service
//! `dev.misa.data`, account `data-key`). Its access list trusts only Misa's
//! own programs, so another program reading it gets a keychain prompt.
//!
//! A missing key is created only when no encrypted data exists yet. If
//! encrypted data exists and the key is gone, Misa refuses to start
//! recording rather than make a new key that cannot read the old data.

use std::fmt;

pub const SERVICE: &str = "dev.misa.data";
/// Debug builds use their own item, so a development run never creates or
/// reads the key that protects the installed app's data.
pub const ACCOUNT: &str = if cfg!(debug_assertions) { "data-key-debug" } else { "data-key" };
pub const KEY_LEN: usize = 32;

/// What a keychain lookup can answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lookup {
    Found([u8; KEY_LEN]),
    NotFound,
    /// The user refused access, or the keychain is locked.
    Refused(i32),
    Failed(i32),
}

/// Where the data key is stored. Tests use a fake; Misa uses the keychain.
pub trait KeyStore {
    fn find(&self) -> Lookup;
    fn add(&self, key: &[u8; KEY_LEN]) -> Result<(), i32>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DataKeyError {
    /// Encrypted data exists but its key is missing from the keychain.
    MissingKeyForExistingData,
    /// The keychain refused access or is locked.
    Refused(i32),
    /// The keychain returned an unexpected status.
    Keychain(i32),
    /// The stored item is not a 32-byte key.
    Malformed,
}

impl fmt::Display for DataKeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingKeyForExistingData => write!(
                f,
                "Misa's data key is missing from the login keychain, but encrypted data exists. \
                 Restore it with `misa key restore`; recording stays off until then"
            ),
            Self::Refused(s) => write!(
                f,
                "the login keychain refused access to Misa's data key (status {s}); \
                 unlock the keychain or allow Misa, then start Misa again"
            ),
            Self::Keychain(s) => write!(f, "the login keychain returned status {s} for Misa's data key"),
            Self::Malformed => write!(f, "the keychain item for Misa's data key is not a 32-byte key"),
        }
    }
}

impl std::error::Error for DataKeyError {}

/// Returns the data key if one is stored, without ever creating one. For
/// programs that only read Misa's data: the window and the command line.
pub fn load(store: &dyn KeyStore) -> Result<Option<[u8; KEY_LEN]>, DataKeyError> {
    match store.find() {
        Lookup::Found(key) => Ok(Some(key)),
        Lookup::NotFound => Ok(None),
        Lookup::Refused(s) => Err(DataKeyError::Refused(s)),
        Lookup::Failed(s) => Err(DataKeyError::Keychain(s)),
    }
}

/// Returns the data key, creating it only when no encrypted data exists.
pub fn load_or_create(
    store: &dyn KeyStore,
    encrypted_data_exists: bool,
) -> Result<[u8; KEY_LEN], DataKeyError> {
    match store.find() {
        Lookup::Found(key) => Ok(key),
        Lookup::Refused(s) => Err(DataKeyError::Refused(s)),
        Lookup::Failed(s) => Err(DataKeyError::Keychain(s)),
        Lookup::NotFound if encrypted_data_exists => Err(DataKeyError::MissingKeyForExistingData),
        Lookup::NotFound => {
            let mut key = [0u8; KEY_LEN];
            rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut key);
            store.add(&key).map_err(DataKeyError::Keychain)?;
            // Read it back so a key that was not stored is never used.
            match store.find() {
                Lookup::Found(stored) if stored == key => Ok(key),
                Lookup::Found(_) => Err(DataKeyError::Malformed),
                Lookup::Refused(s) => Err(DataKeyError::Refused(s)),
                Lookup::NotFound => Err(DataKeyError::Keychain(ERR_ITEM_NOT_FOUND)),
                Lookup::Failed(s) => Err(DataKeyError::Keychain(s)),
            }
        }
    }
}

const ERR_ITEM_NOT_FOUND: i32 = -25300;

/// The data key written for a person to keep: 64 hex digits in 8 groups of
/// 8, so it can be copied by hand and read back with `parse_recovery_code`.
pub fn recovery_code(key: &[u8; KEY_LEN]) -> String {
    let hex: String = key.iter().map(|b| format!("{b:02x}")).collect();
    let groups: Vec<&str> = (0..8).map(|i| &hex[i * 8..i * 8 + 8]).collect();
    groups.join("-")
}

/// Reads a recovery code back. Dashes, spaces and letter case are ignored.
pub fn parse_recovery_code(code: &str) -> Option<[u8; KEY_LEN]> {
    let hex: String = code.chars().filter(|c| *c != '-' && !c.is_whitespace()).collect();
    parse_hex_key(&hex)
}

/// What `restore` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Restored {
    /// The key was stored in the keychain and read back.
    Stored,
    /// The keychain already holds this key; nothing changed.
    AlreadyThere,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestoreError {
    /// The key does not open Misa's data, so storing it would lock the data out.
    WrongKey,
    /// The keychain holds a different key. Misa never replaces one.
    DifferentKeyStored,
    Keychain(DataKeyError),
}

impl fmt::Display for RestoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WrongKey => write!(f, "this recovery code does not open Misa's data; nothing was stored"),
            Self::DifferentKeyStored => {
                write!(f, "the login keychain already holds a different data key for Misa; nothing was changed")
            }
            Self::Keychain(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for RestoreError {}

/// Puts a recovered key back in the keychain. `opens_data` must say whether
/// the key opens Misa's existing data; a key that does not is refused before
/// anything is stored, and a different stored key is never replaced.
pub fn restore(
    store: &dyn KeyStore,
    key: &[u8; KEY_LEN],
    opens_data: impl FnOnce(&[u8; KEY_LEN]) -> bool,
) -> Result<Restored, RestoreError> {
    match store.find() {
        Lookup::Found(stored) if stored == *key => return Ok(Restored::AlreadyThere),
        Lookup::Found(_) => return Err(RestoreError::DifferentKeyStored),
        Lookup::Refused(s) => return Err(RestoreError::Keychain(DataKeyError::Refused(s))),
        Lookup::Failed(s) => return Err(RestoreError::Keychain(DataKeyError::Keychain(s))),
        Lookup::NotFound => {}
    }
    if !opens_data(key) {
        return Err(RestoreError::WrongKey);
    }
    store.add(key).map_err(|s| RestoreError::Keychain(DataKeyError::Keychain(s)))?;
    match store.find() {
        Lookup::Found(stored) if stored == *key => Ok(Restored::Stored),
        Lookup::Found(_) => Err(RestoreError::Keychain(DataKeyError::Malformed)),
        Lookup::Refused(s) => Err(RestoreError::Keychain(DataKeyError::Refused(s))),
        Lookup::NotFound => Err(RestoreError::Keychain(DataKeyError::Keychain(ERR_ITEM_NOT_FOUND))),
        Lookup::Failed(s) => Err(RestoreError::Keychain(DataKeyError::Keychain(s))),
    }
}
fn parse_hex_key(hex: &str) -> Option<[u8; KEY_LEN]> {
    let hex = hex.trim();
    if hex.len() != KEY_LEN * 2 {
        return None;
    }
    let mut key = [0u8; KEY_LEN];
    for (i, byte) in key.iter_mut().enumerate() {
        *byte = u8::from_str_radix(hex.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(key)
}

#[cfg(target_os = "macos")]
pub use mac::LoginKeychain;

#[cfg(target_os = "macos")]
mod mac {
    #![allow(deprecated)] // SecAccess and SecTrustedApplication are the only access-list API.

    use super::{KeyStore, Lookup, ACCOUNT, KEY_LEN, SERVICE};
    use objc2_core_foundation::{CFArray, CFData, CFDictionary, CFRetained, CFString, CFType};
    use objc2_security::{
        kSecAttrAccess, kSecAttrAccount, kSecAttrLabel, kSecAttrService, kSecClass,
        kSecClassGenericPassword, kSecMatchLimit, kSecMatchLimitOne, kSecReturnData,
        kSecValueData, SecAccess, SecItemAdd, SecItemCopyMatching, SecTrustedApplication,
    };
    use std::ffi::CString;
    use std::path::PathBuf;
    use std::ptr::NonNull;

    const ERR_ITEM_NOT_FOUND: i32 = -25300;
    const ERR_AUTH_FAILED: i32 = -25293;
    const ERR_INTERACTION_NOT_ALLOWED: i32 = -25308;
    const ERR_USER_CANCELED: i32 = -128;

    /// The login keychain item, trusted for the given programs.
    pub struct LoginKeychain {
        trusted: Vec<PathBuf>,
    }

    impl LoginKeychain {
        /// Trusts the programs of the Misa.app that holds the running program:
        /// `Contents/MacOS/misa` and the timeline helper. Outside a bundle,
        /// trusts only the running program.
        pub fn for_this_app() -> std::io::Result<Self> {
            let exe = std::env::current_exe()?.canonicalize()?;
            Ok(Self { trusted: trusted_programs(&exe) })
        }
    }

    pub(super) fn trusted_programs(exe: &std::path::Path) -> Vec<PathBuf> {
        let contents = exe
            .ancestors()
            .find(|p| p.file_name().is_some_and(|n| n == "Contents"))
            .filter(|c| c.parent().is_some_and(|a| a.extension().is_some_and(|e| e == "app")));
        // The timeline helper lives inside the main app, so find the outermost bundle.
        let outer = contents.and_then(|c| {
            c.ancestors()
                .filter(|p| p.file_name().is_some_and(|n| n == "Contents"))
                .last()
                .map(|p| p.to_path_buf())
        });
        match outer {
            Some(contents) => vec![
                contents.join("MacOS/misa"),
                misa_core::window_program_in(&misa_core::window_helper_in(&contents)),
            ],
            None => vec![exe.to_path_buf()],
        }
    }

    fn cf(s: &str) -> CFRetained<CFString> {
        CFString::from_str(s)
    }

    impl KeyStore for LoginKeychain {
        fn find(&self) -> Lookup {
            let service = cf(SERVICE);
            let account = cf(ACCOUNT);
            let keys: [&CFType; 5] = unsafe {
                [kSecClass, kSecAttrService, kSecAttrAccount, kSecReturnData, kSecMatchLimit]
                    .map(|k| k.as_ref())
            };
            let values: [&CFType; 5] = unsafe {
                [
                    kSecClassGenericPassword.as_ref(),
                    service.as_ref(),
                    account.as_ref(),
                    objc2_core_foundation::CFBoolean::new(true).as_ref(),
                    kSecMatchLimitOne.as_ref(),
                ]
            };
            let query = CFDictionary::from_slices(&keys, &values);
            let mut out: *const CFType = std::ptr::null();
            let status = unsafe { SecItemCopyMatching(query.as_opaque(), &mut out) };
            match status {
                0 => {
                    let Some(ptr) = NonNull::new(out as *mut CFType) else {
                        return Lookup::Failed(status);
                    };
                    let item = unsafe { CFRetained::from_raw(ptr) };
                    let Ok(data) = item.downcast::<CFData>() else {
                        return Lookup::Failed(status);
                    };
                    match <[u8; KEY_LEN]>::try_from(data.to_vec().as_slice()) {
                        Ok(key) => Lookup::Found(key),
                        Err(_) => Lookup::Failed(status),
                    }
                }
                ERR_ITEM_NOT_FOUND => Lookup::NotFound,
                ERR_AUTH_FAILED | ERR_INTERACTION_NOT_ALLOWED | ERR_USER_CANCELED => {
                    Lookup::Refused(status)
                }
                other => Lookup::Failed(other),
            }
        }

        fn add(&self, key: &[u8; KEY_LEN]) -> Result<(), i32> {
            let mut apps: Vec<CFRetained<SecTrustedApplication>> = Vec::new();
            for path in &self.trusted {
                let c = CString::new(path.as_os_str().as_encoded_bytes()).map_err(|_| -50)?;
                let mut app: *mut SecTrustedApplication = std::ptr::null_mut();
                let s = unsafe {
                    SecTrustedApplication::create_from_path(c.as_ptr(), NonNull::from(&mut app))
                };
                let app = NonNull::new(app).filter(|_| s == 0).ok_or(s)?;
                apps.push(unsafe { CFRetained::from_raw(app) });
            }
            let list = CFArray::from_retained_objects(&apps);
            let mut access: *mut SecAccess = std::ptr::null_mut();
            let s = unsafe {
                SecAccess::create(&cf("Misa data key"), Some(list.as_opaque()), NonNull::from(&mut access))
            };
            let access = NonNull::new(access).filter(|_| s == 0).ok_or(s)?;
            let access = unsafe { CFRetained::from_raw(access) };

            let service = cf(SERVICE);
            let account = cf(ACCOUNT);
            let label = cf("Misa data key");
            let data = CFData::from_buffer(key);
            let keys: [&CFType; 6] = unsafe {
                [kSecClass, kSecAttrService, kSecAttrAccount, kSecAttrLabel, kSecValueData, kSecAttrAccess]
                    .map(|k| k.as_ref())
            };
            let values: [&CFType; 6] = unsafe {
                [
                    kSecClassGenericPassword.as_ref(),
                    service.as_ref(),
                    account.as_ref(),
                    label.as_ref(),
                    data.as_ref(),
                    access.as_ref(),
                ]
            };
            let attrs = CFDictionary::from_slices(&keys, &values);
            match unsafe { SecItemAdd(attrs.as_opaque(), std::ptr::null_mut()) } {
                0 => Ok(()),
                s => Err(s),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct Fake {
        stored: RefCell<Option<[u8; KEY_LEN]>>,
        answer: Option<Lookup>,
        drops_adds: bool,
        adds: RefCell<usize>,
    }

    impl Fake {
        fn empty() -> Self {
            Self { stored: RefCell::new(None), answer: None, drops_adds: false, adds: RefCell::new(0) }
        }
        fn answering(l: Lookup) -> Self {
            Self { answer: Some(l), ..Self::empty() }
        }
    }

    impl KeyStore for Fake {
        fn find(&self) -> Lookup {
            if let Some(a) = &self.answer {
                return a.clone();
            }
            match *self.stored.borrow() {
                Some(k) => Lookup::Found(k),
                None => Lookup::NotFound,
            }
        }
        fn add(&self, key: &[u8; KEY_LEN]) -> Result<(), i32> {
            *self.adds.borrow_mut() += 1;
            if !self.drops_adds {
                *self.stored.borrow_mut() = Some(*key);
            }
            Ok(())
        }
    }

    #[test]
    fn a_recovery_code_reads_back_to_the_same_key() {
        let mut key = [0u8; KEY_LEN];
        for (i, b) in key.iter_mut().enumerate() {
            *b = (i as u8).wrapping_mul(37).wrapping_add(0xa5);
        }
        let code = recovery_code(&key);
        assert_eq!(code.len(), 64 + 7);
        assert!(code.split('-').all(|g| g.len() == 8) && code.split('-').count() == 8);
        assert_eq!(parse_recovery_code(&code), Some(key));
        let retyped = format!("  {}\n", code.to_uppercase().replace('-', " "));
        assert_eq!(parse_recovery_code(&retyped), Some(key));
        assert_eq!(parse_recovery_code(&code[..code.len() - 1]), None);
        assert_eq!(parse_recovery_code(&format!("{}x", &code[..code.len() - 1])), None);
    }

    #[test]
    fn restore_stores_a_key_that_opens_the_data_and_reads_it_back() {
        let f = Fake::empty();
        assert_eq!(restore(&f, &[9; KEY_LEN], |_| true), Ok(Restored::Stored));
        assert_eq!(*f.stored.borrow(), Some([9; KEY_LEN]));
        assert_eq!(restore(&f, &[9; KEY_LEN], |_| true), Ok(Restored::AlreadyThere));
        assert_eq!(*f.adds.borrow(), 1);
    }

    #[test]
    fn restore_refuses_a_key_that_does_not_open_the_data() {
        let f = Fake::empty();
        assert_eq!(restore(&f, &[9; KEY_LEN], |_| false), Err(RestoreError::WrongKey));
        assert_eq!(*f.adds.borrow(), 0);
    }

    #[test]
    fn restore_never_replaces_a_different_stored_key() {
        let f = Fake::empty();
        *f.stored.borrow_mut() = Some([1; KEY_LEN]);
        assert_eq!(restore(&f, &[9; KEY_LEN], |_| true), Err(RestoreError::DifferentKeyStored));
        assert_eq!(*f.stored.borrow(), Some([1; KEY_LEN]));
        assert_eq!(*f.adds.borrow(), 0);
    }

    #[test]
    fn restore_reports_a_key_the_keychain_did_not_keep() {
        let f = Fake { drops_adds: true, ..Fake::empty() };
        assert!(matches!(restore(&f, &[9; KEY_LEN], |_| true), Err(RestoreError::Keychain(_))));
    }

    #[test]
    fn a_stored_key_is_returned_and_nothing_is_added() {
        let f = Fake::empty();
        *f.stored.borrow_mut() = Some([7; KEY_LEN]);
        assert_eq!(load_or_create(&f, true), Ok([7; KEY_LEN]));
        assert_eq!(*f.adds.borrow(), 0);
    }

    #[test]
    fn a_missing_key_is_created_only_when_no_encrypted_data_exists() {
        let f = Fake::empty();
        let key = load_or_create(&f, false).unwrap();
        assert_eq!(*f.adds.borrow(), 1);
        assert_eq!(*f.stored.borrow(), Some(key));
        assert_ne!(key, [0; KEY_LEN]);
    }

    #[test]
    fn a_missing_key_with_encrypted_data_is_an_error_and_no_new_key_is_made() {
        let f = Fake::empty();
        assert_eq!(load_or_create(&f, true), Err(DataKeyError::MissingKeyForExistingData));
        assert_eq!(*f.adds.borrow(), 0);
    }

    #[test]
    fn a_key_the_keychain_did_not_keep_is_never_used() {
        let f = Fake { drops_adds: true, ..Fake::empty() };
        assert_eq!(load_or_create(&f, false), Err(DataKeyError::Keychain(-25300)));
    }

    #[test]
    fn a_refused_or_locked_keychain_is_an_error_and_no_new_key_is_made() {
        for status in [-25293, -25308, -128] {
            let f = Fake::answering(Lookup::Refused(status));
            assert_eq!(load_or_create(&f, false), Err(DataKeyError::Refused(status)));
            assert_eq!(*f.adds.borrow(), 0);
        }
    }

    #[test]
    fn loading_returns_a_stored_key_and_never_makes_one() {
        let f = Fake::answering(Lookup::Found([3; KEY_LEN]));
        assert_eq!(load(&f), Ok(Some([3; KEY_LEN])));
        let f = Fake::empty();
        assert_eq!(load(&f), Ok(None));
        assert_eq!(*f.adds.borrow(), 0);
        let f = Fake::answering(Lookup::Refused(-25293));
        assert_eq!(load(&f), Err(DataKeyError::Refused(-25293)));
        let f = Fake::answering(Lookup::Failed(-1));
        assert_eq!(load(&f), Err(DataKeyError::Keychain(-1)));
    }

    #[test]
    fn debug_builds_never_touch_the_installed_apps_key() {
        assert_eq!(ACCOUNT == "data-key", !cfg!(debug_assertions));
    }

    #[test]
    fn hex_keys_parse_only_at_exactly_64_hex_digits() {
        assert_eq!(parse_hex_key(&"ab".repeat(32)), Some([0xab; KEY_LEN]));
        assert_eq!(parse_hex_key(&"ab".repeat(31)), None);
        assert_eq!(parse_hex_key(&"ab".repeat(33)), None);
        assert_eq!(parse_hex_key(&"zz".repeat(32)), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_access_list_trusts_both_programs_of_the_outer_app() {
        let exe = std::path::Path::new(
            "/Applications/Misa.app/Contents/Helpers/Misa.app/Contents/MacOS/misa-timeline",
        );
        let list = mac::trusted_programs(exe);
        assert_eq!(
            list,
            vec![
                std::path::PathBuf::from("/Applications/Misa.app/Contents/MacOS/misa"),
                // Spelled out, so a change to where the recorder starts the
                // window from shows here as a failure.
                std::path::PathBuf::from("/Applications/Misa.app/Contents/Helpers/Misa.app/Contents/MacOS/misa-timeline"),
            ]
        );
        let bare = std::path::Path::new("/tmp/target/debug/misa");
        assert_eq!(mac::trusted_programs(bare), vec![bare.to_path_buf()]);
    }
}
