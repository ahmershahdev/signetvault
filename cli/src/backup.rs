use std::path::Path;

use anyhow::{Context, Result, ensure};
use bdk_wallet::{
    descriptor::ExtendedDescriptor,
    miniscript::{ForEachKey, descriptor::DescriptorPublicKey},
};
use serde::{Deserialize, Serialize};
use signetvault_core::{KeychainKind, bitcoin::Network, check_network, descriptors};

use crate::Store;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DescriptorBackup {
    version: u32,
    network: Network,
    receive_descriptor: String,
    change_descriptor: String,
    last_receive_index: Option<u32>,
    last_change_index: Option<u32>,
}

impl Store {
    pub fn backup(&self) -> DescriptorBackup {
        let wallet = &self.wallet;
        DescriptorBackup {
            version: 1,
            network: wallet.network(),
            receive_descriptor: wallet.public_descriptor(KeychainKind::External).to_string(),
            change_descriptor: wallet.public_descriptor(KeychainKind::Internal).to_string(),
            last_receive_index: wallet.derivation_index(KeychainKind::External),
            last_change_index: wallet.derivation_index(KeychainKind::Internal),
        }
    }

    pub fn restore(path: &Path, network: Network, backup: DescriptorBackup) -> Result<Self> {
        check_network(network)?;
        ensure!(backup.version == 1, "unknown descriptor backup version");
        ensure!(
            backup.network == network,
            "backup network differs from wallet network"
        );
        let receive: ExtendedDescriptor = backup
            .receive_descriptor
            .parse()
            .ok()
            .context("invalid public receive descriptor")?;
        let change: ExtendedDescriptor = backup
            .change_descriptor
            .parse()
            .ok()
            .context("invalid public change descriptor")?;
        let mut keys = Vec::new();
        let public = receive.for_each_key(|key| {
            if let DescriptorPublicKey::XPub(key) = key {
                keys.push(key.xkey);
                true
            } else {
                false
            }
        });
        ensure!(public, "backup must contain extended public keys");
        let keys = keys
            .try_into()
            .ok()
            .context("backup requires three public keys")?;
        let [expected_receive, expected_change] = descriptors(network, keys)?;
        ensure!(
            receive == expected_receive.parse::<ExtendedDescriptor>()?
                && change == expected_change.parse::<ExtendedDescriptor>()?,
            "descriptors do not match the SignetVault policy"
        );
        ensure!(
            [backup.last_receive_index, backup.last_change_index]
                .into_iter()
                .flatten()
                .all(|index| index < (1 << 31)),
            "backup contains an invalid derivation index"
        );
        let mut store = Self::init(path, network, keys)?;
        for (kind, index) in [
            (KeychainKind::External, backup.last_receive_index),
            (KeychainKind::Internal, backup.last_change_index),
        ] {
            if let Some(index) = index {
                store.wallet.reveal_addresses_to(kind, index).for_each(drop);
            }
        }
        store.persist()?;
        Ok(store)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use signetvault_core::generate_key;

    #[test]
    fn backup_preserves_policy_and_next_address_without_private_keys() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let network = Network::Regtest;
        let source = directory.path().join("source.sqlite");
        let target = directory.path().join("restored.sqlite");
        let keys = [
            generate_key(network)?.1,
            generate_key(network)?.1,
            generate_key(network)?.1,
        ];
        let mut original = Store::init(&source, network, keys)?;
        original.receive()?;
        original.wallet.reveal_next_address(KeychainKind::Internal);
        let json = serde_json::to_string(&original.backup())?;
        assert!(!json.contains("tprv"));
        let mut invalid = original.backup();
        let (secret, _) = generate_key(network)?;
        invalid.receive_descriptor = format!("wpkh({secret}/0/*)");
        assert!(Store::restore(&target, network, invalid).is_err());
        assert!(!target.exists());
        assert!(Store::restore(&target, Network::Signet, serde_json::from_str(&json)?).is_err());
        let mut restored = Store::restore(&target, network, serde_json::from_str(&json)?)?;
        assert_eq!(restored.receive()?, original.receive()?);
        assert_eq!(
            restored.wallet.derivation_index(KeychainKind::Internal),
            Some(0)
        );
        drop(restored);
        assert!(Store::restore(&target, network, serde_json::from_str(&json)?).is_err());
        Ok(())
    }
}
