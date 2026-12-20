//! macOS Keychain adapter for the vidpipe core's [`Secrets`] port.
//!
//! Each secret is a generic password item: the service is `vidpipe`, and the
//! account is [`SecretKey::account`], such as `facebook.app-secret`. On other
//! systems every call fails, so the rest of vidpipe still builds and tests.

use vidpipe_core::{SecretKey, Secrets, SecretsError};

/// The Keychain service every vidpipe item is saved under.
pub const SERVICE: &str = "vidpipe";

pub struct KeychainSecrets {
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    service: String,
}

impl Default for KeychainSecrets {
    fn default() -> Self {
        Self::new()
    }
}

impl KeychainSecrets {
    pub fn new() -> Self {
        Self::with_service(SERVICE)
    }

    /// Items under another service, such as a test's own.
    pub fn with_service(service: &str) -> Self {
        Self {
            service: service.to_owned(),
        }
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use security_framework::base::Error;
    use security_framework::passwords::{
        delete_generic_password, get_generic_password, set_generic_password,
    };

    use super::*;

    /// `errSecItemNotFound`.
    const ITEM_NOT_FOUND: i32 = -25300;

    fn raw(key: &SecretKey, action: &str, error: Error) -> SecretsError {
        // The error carries an OSStatus and its message, never the value.
        SecretsError::new(format!(
            "Keychain {action} of {}: {error} (OSStatus {})",
            key.account(),
            error.code()
        ))
    }

    impl Secrets for KeychainSecrets {
        fn read(&mut self, key: &SecretKey) -> Result<Option<String>, SecretsError> {
            match get_generic_password(&self.service, &key.account()) {
                Ok(bytes) => String::from_utf8(bytes).map(Some).map_err(|_| {
                    SecretsError::new(format!("Keychain item {} isn't valid UTF-8", key.account()))
                }),
                Err(error) if error.code() == ITEM_NOT_FOUND => Ok(None),
                Err(error) => Err(raw(key, "read", error)),
            }
        }

        fn write(&mut self, key: &SecretKey, value: &str) -> Result<(), SecretsError> {
            set_generic_password(&self.service, &key.account(), value.as_bytes())
                .map_err(|error| raw(key, "write", error))
        }

        fn delete(&mut self, key: &SecretKey) -> Result<(), SecretsError> {
            match delete_generic_password(&self.service, &key.account()) {
                Ok(()) => Ok(()),
                Err(error) if error.code() == ITEM_NOT_FOUND => Ok(()),
                Err(error) => Err(raw(key, "delete", error)),
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
impl Secrets for KeychainSecrets {
    fn read(&mut self, key: &SecretKey) -> Result<Option<String>, SecretsError> {
        Err(unavailable(key))
    }

    fn write(&mut self, key: &SecretKey, _value: &str) -> Result<(), SecretsError> {
        Err(unavailable(key))
    }

    fn delete(&mut self, key: &SecretKey) -> Result<(), SecretsError> {
        Err(unavailable(key))
    }
}

#[cfg(not(target_os = "macos"))]
fn unavailable(key: &SecretKey) -> SecretsError {
    SecretsError::new(format!(
        "Keychain access to {} failed: the Keychain is available only on macOS",
        key.account()
    ))
}
