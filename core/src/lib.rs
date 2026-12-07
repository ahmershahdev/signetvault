use anyhow::{Context, Result, ensure};
pub use bdk_wallet::{KeychainKind, Wallet, bitcoin};
use bitcoin::{
    Address, Amount, FeeRate, Network, NetworkKind, Psbt, Transaction,
    bip32::{Xpriv, Xpub},
    secp256k1::{Secp256k1, rand},
};

pub mod fees;
pub mod privacy;
pub mod psbt;

pub fn check_network(network: Network) -> Result<()> {
    ensure!(
        matches!(network, Network::Signet | Network::Regtest),
        "only signet and regtest are supported"
    );
    Ok(())
}

pub fn generate_key(network: Network) -> Result<(Xpriv, Xpub)> {
    check_network(network)?;
    let secret = Xpriv::new_master(network, &rand::random::<[u8; 32]>())?;
    Ok((secret, Xpub::from_priv(&Secp256k1::new(), &secret)))
}

pub fn descriptors(network: Network, keys: [Xpub; 3]) -> Result<[String; 2]> {
    check_network(network)?;
    ensure!(
        keys.iter()
            .all(|key| key.network == NetworkKind::Test && key.depth == 0),
        "all three keys must be test-network master extended public keys"
    );
    ensure!(
        keys[0].fingerprint() != keys[1].fingerprint()
            && keys[0].fingerprint() != keys[2].fingerprint()
            && keys[1].fingerprint() != keys[2].fingerprint(),
        "signer fingerprints must be distinct"
    );
    Ok([0, 1].map(|branch| {
        let paths = keys.map(|key| format!("{key}/{branch}/*"));
        format!("wsh(sortedmulti(2,{}))", paths.join(","))
    }))
}

pub fn fee_rate(sat_vb: u64) -> Result<FeeRate> {
    ensure!(sat_vb > 0, "fee rate must be positive");
    let rate = FeeRate::from_sat_per_vb(sat_vb).context("fee rate out of range")?;
    ensure!(
        rate.fee_vb(1_000_000)
            .is_some_and(|fee| fee <= Amount::MAX_MONEY),
        "fee rate out of range"
    );
    Ok(rate)
}

pub fn build_payment(wallet: &mut Wallet, address: &str, sats: u64, sat_vb: u64) -> Result<Psbt> {
    check_network(wallet.network())?;
    let script = address
        .parse::<Address<_>>()?
        .require_network(wallet.network())?
        .script_pubkey();
    let amount = Amount::from_sat(sats);
    ensure!(
        amount >= script.minimal_non_dust(),
        "recipient amount is dust"
    );
    ensure!(
        amount <= Amount::MAX_MONEY,
        "recipient amount is out of range"
    );
    let rate = fee_rate(sat_vb)?;
    let change = wallet
        .reveal_next_address(KeychainKind::Internal)
        .address
        .script_pubkey();
    let mut builder = wallet.build_tx();
    builder
        .add_recipient(script, amount)
        .drain_to(change)
        .fee_rate(rate);
    Ok(builder.finish()?)
}

pub fn finalize(wallet: &Wallet, mut psbt: Psbt) -> Result<Transaction> {
    use bdk_wallet::miniscript::psbt::PsbtExt;

    psbt::review(wallet, &psbt)?;
    psbt.finalize_mut(wallet.secp_ctx())
        .map_err(|errors| anyhow::anyhow!("could not finalize PSBT: {errors:?}"))?;
    Ok(psbt.extract_tx()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_mainnet_and_duplicate_signers() -> Result<()> {
        assert!(generate_key(Network::Bitcoin).is_err());
        let (_, key) = generate_key(Network::Signet)?;
        assert!(descriptors(Network::Regtest, [key; 3]).is_err());
        assert!(descriptors(Network::Bitcoin, [key; 3]).is_err());
        Ok(())
    }

    #[test]
    fn derives_distinct_receive_and_change_scripts() -> Result<()> {
        let network = Network::Regtest;
        let keys = [
            generate_key(network)?.1,
            generate_key(network)?.1,
            generate_key(network)?.1,
        ];
        let [external, internal] = descriptors(network, keys)?;
        let wallet = Wallet::create(external, internal)
            .network(network)
            .create_wallet_no_persist()?;
        let receive = wallet.peek_address(KeychainKind::External, 0).address;
        let change = wallet.peek_address(KeychainKind::Internal, 0).address;
        assert!(receive.script_pubkey().is_p2wsh());
        assert_ne!(receive, change);
        assert_ne!(
            receive,
            wallet.peek_address(KeychainKind::External, 1).address
        );
        Ok(())
    }
}
