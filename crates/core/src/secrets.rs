use crate::PageId;

/// Keeps secrets out of the Store and out of logs. Implemented by the macOS
/// Keychain adapter, and by [`crate::fakes::InMemorySecrets`] in tests.
pub trait Secrets: Send {
    /// The saved value, or `None` if nothing is saved under `key`.
    fn read(&mut self, key: &SecretKey) -> Result<Option<String>, SecretsError>;
    /// Saves `value` under `key`, replacing any earlier value.
    fn write(&mut self, key: &SecretKey, value: &str) -> Result<(), SecretsError>;
    /// Removes `key`. Removing a key that isn't saved is not an error.
    fn delete(&mut self, key: &SecretKey) -> Result<(), SecretsError>;
}

/// What a secret is for.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SecretKey {
    /// The App ID of the Owner's own Facebook developer app.
    FacebookAppId,
    /// The App Secret of that app.
    FacebookAppSecret,
    /// The long-lived Facebook user token.
    FacebookUserToken,
    /// A Page token, which doesn't expire.
    PageToken(PageId),
}

impl SecretKey {
    /// A stable name for the key, used as the Keychain account name.
    pub fn account(&self) -> String {
        match self {
            SecretKey::FacebookAppId => "facebook.app-id".to_owned(),
            SecretKey::FacebookAppSecret => "facebook.app-secret".to_owned(),
            SecretKey::FacebookUserToken => "facebook.user-token".to_owned(),
            SecretKey::PageToken(page) => format!("facebook.page-token.{}", page.0),
        }
    }
}

/// A Secrets failure, carrying the raw error for "Show details". It must never
/// contain a secret value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretsError {
    pub details: String,
}

impl SecretsError {
    pub fn new(details: impl Into<String>) -> Self {
        Self {
            details: details.into(),
        }
    }
}

impl std::fmt::Display for SecretsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.details)
    }
}

impl std::error::Error for SecretsError {}
