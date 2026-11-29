//! A CLIProxyAPI server's connection: configured once and shared by every upstream's card. Its
//! address and management key are one credential-store item; a marker beside the app data says
//! the server is configured without reading the store.

use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

use super::client::{server_root, CliProxyApiError};

pub(crate) const CREDENTIAL_SERVICE: &str = "io.github.deviffyy.openquota.cliproxyapi";

/// Where a server's connection is kept. The app keeps it in the operating system's credential
/// store; tests keep it in memory.
pub(crate) trait SecretStore: Send + Sync {
    fn read(&self, account: &str) -> Result<Option<Vec<u8>>, String>;
    fn write(&self, account: &str, value: &[u8]) -> Result<(), String>;
    fn delete(&self, account: &str) -> Result<(), String>;
}

pub(crate) struct SystemStore;

impl SecretStore for SystemStore {
    fn read(&self, account: &str) -> Result<Option<Vec<u8>>, String> {
        crate::providers::credential_store::read_owned_password(CREDENTIAL_SERVICE, account)
    }

    fn write(&self, account: &str, value: &[u8]) -> Result<(), String> {
        crate::providers::credential_store::write_owned_password(CREDENTIAL_SERVICE, account, value)
    }

    fn delete(&self, account: &str) -> Result<(), String> {
        crate::providers::credential_store::delete_owned_password(CREDENTIAL_SERVICE, account)
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct StoredServer {
    /// The server root, as [`server_root`] normalizes it.
    pub(crate) address: String,
    pub(crate) key: String,
}

impl Drop for StoredServer {
    fn drop(&mut self) {
        self.key.zeroize();
    }
}

impl StoredServer {
    pub(crate) fn state(&self) -> CliProxyApiConfigState {
        CliProxyApiConfigState {
            configured: true,
            address: self.address.clone(),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CliProxyApiConfigInput {
    pub address: String,
    /// Blank keeps the saved key when the address names the same server.
    #[serde(default)]
    pub management_key: String,
}

impl Drop for CliProxyApiConfigInput {
    fn drop(&mut self) {
        self.management_key.zeroize();
    }
}

/// A server's connection as the editor shows it. The key never leaves the backend; a saved
/// one is kept by a save with a blank key to the same address.
#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CliProxyApiConfigState {
    pub configured: bool,
    pub address: String,
}

/// A saved or removed connection, and a warning when OpenQuota could not finish bringing its
/// cards in line with it.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CliProxyApiConfigOutcome {
    #[serde(flatten)]
    pub state: CliProxyApiConfigState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

/// The connection a save stores: `input` checked against the saved connection, whose key a
/// blank field keeps for the same server, and against every other server's.
pub(crate) fn connection_for_save(
    input: &CliProxyApiConfigInput,
    saved: Option<&StoredServer>,
    others: &[StoredServer],
) -> Result<StoredServer, CliProxyApiError> {
    let address = server_root(&input.address)?;
    let entered = input.management_key.trim();
    let key = if entered.is_empty() {
        saved
            .filter(|saved| saved.address == address)
            .map(|saved| saved.key.clone())
            .ok_or(CliProxyApiError::MissingKey)?
    } else {
        entered.to_owned()
    };
    // The same server with the same key is the same connection; another key is another view.
    if others
        .iter()
        .any(|other| other.address == address && other.key == key)
    {
        return Err(CliProxyApiError::Duplicate);
    }
    Ok(StoredServer { address, key })
}

impl std::fmt::Debug for StoredServer {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("StoredServer")
            .field("address", &self.address)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(address: &str, key: &str) -> CliProxyApiConfigInput {
        CliProxyApiConfigInput {
            address: address.into(),
            management_key: key.into(),
        }
    }

    fn server(address: &str, key: &str) -> StoredServer {
        StoredServer {
            address: address.into(),
            key: key.into(),
        }
    }

    #[test]
    fn a_blank_key_keeps_the_saved_one_only_for_the_same_server() {
        let saved = server("http://127.0.0.1:8317", "secret");
        let kept =
            connection_for_save(&input("http://127.0.0.1:8317/v1", ""), Some(&saved), &[]).unwrap();
        assert_eq!(kept.key, "secret");
        assert_eq!(kept.address, "http://127.0.0.1:8317");
        assert_eq!(
            connection_for_save(&input("http://10.0.0.2:8317", " "), Some(&saved), &[]),
            Err(CliProxyApiError::MissingKey)
        );
        assert_eq!(
            connection_for_save(&input("http://10.0.0.2:8317", ""), None, &[]),
            Err(CliProxyApiError::MissingKey)
        );
        let replaced =
            connection_for_save(&input("http://10.0.0.2:8317", " new "), Some(&saved), &[])
                .unwrap();
        assert_eq!(replaced.key, "new");
    }

    #[test]
    fn the_same_server_and_key_is_refused_but_another_key_is_accepted() {
        let others = [server("http://127.0.0.1:8317", "secret")];
        assert_eq!(
            connection_for_save(
                &input("http://127.0.0.1:8317/v8/management", "secret"),
                None,
                &others
            ),
            Err(CliProxyApiError::Duplicate)
        );
        assert!(
            connection_for_save(&input("http://127.0.0.1:8317", "other"), None, &others).is_ok()
        );
        assert!(
            connection_for_save(&input("http://127.0.0.1:9000", "secret"), None, &others).is_ok()
        );
    }

    #[test]
    fn the_state_never_carries_the_key() {
        let state = serde_json::to_value(server("http://h:1", "secret").state()).unwrap();
        assert_eq!(
            state,
            serde_json::json!({"configured": true, "address": "http://h:1"})
        );
    }
}
