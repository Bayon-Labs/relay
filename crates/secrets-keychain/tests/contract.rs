//! Contract tests for the Keychain Secrets: what the pipeline core relies on.
//!
//! The real Keychain only exists on macOS, and touching it can prompt, so the
//! macOS test is ignored by default. On the Mac run:
//! `cargo test -p vidpipe-secrets-keychain -- --ignored`

use vidpipe_core::{SecretKey, Secrets};
use vidpipe_secrets_keychain::KeychainSecrets;

#[cfg(target_os = "macos")]
#[test]
#[ignore = "uses the real macOS Keychain"]
fn secrets_are_written_read_replaced_and_deleted_in_the_keychain() {
    let mut secrets = KeychainSecrets::with_service("vidpipe.contract-test");
    let key = SecretKey::PageToken(vidpipe_core::PageId("contract-test".into()));
    secrets.delete(&key).unwrap();

    assert_eq!(secrets.read(&key).unwrap(), None);
    secrets.write(&key, "first").unwrap();
    assert_eq!(secrets.read(&key).unwrap().as_deref(), Some("first"));
    secrets.write(&key, "second").unwrap();
    assert_eq!(secrets.read(&key).unwrap().as_deref(), Some("second"));
    secrets.delete(&key).unwrap();
    assert_eq!(secrets.read(&key).unwrap(), None);
    // Deleting what isn't there is fine.
    secrets.delete(&key).unwrap();
}

#[cfg(not(target_os = "macos"))]
#[test]
fn off_macos_every_call_fails_with_a_plain_error_and_never_a_secret() {
    let mut secrets = KeychainSecrets::new();
    let key = SecretKey::FacebookAppSecret;

    let error = secrets.write(&key, "the-app-secret").unwrap_err();

    assert!(error.details.contains("only on macOS"), "{}", error.details);
    assert!(!error.details.contains("the-app-secret"));
    assert!(secrets.read(&key).is_err());
    assert!(secrets.delete(&key).is_err());
}
