use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, anyhow, ensure};
use serde::Serialize;

use crate::{
    KeychainKind, Wallet,
    bitcoin::{
        Address, EcdsaSighashType, Psbt, PublicKey, ScriptBuf, TxOut,
        bip32::{ChildNumber, Fingerprint, Xpriv},
        hashes::Hash,
        secp256k1::Message,
        sighash::SighashCache,
    },
    check_network,
};

#[derive(Debug, Serialize)]
pub struct Output {
    pub destination: String,
    pub sats: u64,
    pub wallet_owned: bool,
}

#[derive(Debug, Serialize)]
pub struct Review {
    pub txid: String,
    pub fee_sats: u64,
    pub outputs: Vec<Output>,
    pub signers: Vec<Signer>,
    pub inputs: usize,
    pub ready: bool,
}

#[derive(Debug, Serialize)]
pub struct Signer {
    pub fingerprint: String,
    pub signed_inputs: usize,
}

fn branch_and_index(path: &[ChildNumber]) -> Result<(KeychainKind, u32)> {
    match path {
        [
            ChildNumber::Normal {
                index: branch @ (0 | 1),
            },
            ChildNumber::Normal { index },
        ] => {
            let keychain = if *branch == 0 {
                KeychainKind::External
            } else {
                KeychainKind::Internal
            };
            Ok((keychain, *index))
        }
        _ => Err(anyhow!("invalid signer derivation path")),
    }
}

fn previous_output(index: usize, psbt: &Psbt) -> Result<&TxOut> {
    let input = &psbt.inputs[index];
    let outpoint = psbt.unsigned_tx.input[index].previous_output;
    let previous = input
        .non_witness_utxo
        .as_ref()
        .context("previous transaction is required")?;
    ensure!(
        previous.compute_txid() == outpoint.txid,
        "previous transaction ID mismatch"
    );
    let output = previous
        .output
        .get(outpoint.vout as usize)
        .context("invalid previous output index")?;
    ensure!(
        input.witness_utxo.as_ref() == Some(output),
        "previous output metadata mismatch"
    );
    Ok(output)
}

fn wallet_script(wallet: &Wallet, psbt: &Psbt, index: usize) -> Result<()> {
    let input = &psbt.inputs[index];
    let output = previous_output(index, psbt)?;
    let witness = input
        .witness_script
        .as_ref()
        .context("witness script is required")?;
    let (_, path) = input
        .bip32_derivation
        .values()
        .next()
        .context("signer origins are required")?;
    let (branch, address_index) = branch_and_index(path.as_ref())?;
    let expected = wallet
        .peek_address(branch, address_index)
        .address
        .script_pubkey();
    ensure!(
        output.script_pubkey == expected && witness.to_p2wsh() == expected,
        "input is outside the wallet policy"
    );

    let descriptor = wallet
        .public_descriptor(branch)
        .at_derivation_index(address_index)?;
    let expected_sources = {
        use bdk_wallet::miniscript::ForEachKey;
        let mut sources = BTreeMap::new();
        descriptor.for_each_key(|key| {
            let (Some(path), Ok(public)) = (
                key.full_derivation_path(),
                key.derive_public_key(wallet.secp_ctx()),
            ) else {
                return false;
            };
            sources.insert(public.inner, (key.master_fingerprint(), path));
            true
        });
        sources
    };
    ensure!(
        input.bip32_derivation == expected_sources,
        "signer origins do not match wallet policy"
    );
    Ok(())
}

pub fn review(wallet: &Wallet, psbt: &Psbt) -> Result<Review> {
    check_network(wallet.network())?;
    let tx = &psbt.unsigned_tx;
    ensure!(
        !tx.input.is_empty() && !tx.output.is_empty(),
        "empty transaction"
    );
    ensure!(
        psbt.inputs.len() == tx.input.len() && psbt.outputs.len() == tx.output.len(),
        "invalid PSBT maps"
    );
    let mut outpoints = BTreeSet::new();
    let mut counts = BTreeMap::<Fingerprint, usize>::new();
    let mut cache = SighashCache::new(tx);
    let mut ready = true;
    for (index, (txin, input)) in tx.input.iter().zip(&psbt.inputs).enumerate() {
        ensure!(outpoints.insert(txin.previous_output), "duplicate input");
        ensure!(
            input.final_script_sig.is_none() && input.final_script_witness.is_none(),
            "expected a partial PSBT"
        );
        ensure!(
            input.ecdsa_hash_ty()? == EcdsaSighashType::All,
            "only SIGHASH_ALL is supported"
        );
        wallet_script(wallet, psbt, index)?;
        for (fingerprint, _) in input.bip32_derivation.values() {
            counts.entry(*fingerprint).or_default();
        }
        let previous = previous_output(index, psbt)?;
        let witness = input
            .witness_script
            .as_ref()
            .context("missing witness script")?;
        let hash =
            cache.p2wsh_signature_hash(index, witness, previous.value, EcdsaSighashType::All)?;
        for (key, signature) in &input.partial_sigs {
            let (fingerprint, _) = input
                .bip32_derivation
                .get(&key.inner)
                .context("signature from an unknown signer")?;
            ensure!(
                *key == PublicKey::new(key.inner)
                    && signature.sighash_type == EcdsaSighashType::All,
                "invalid signature type"
            );
            wallet.secp_ctx().verify_ecdsa(
                &Message::from_digest(hash.to_byte_array()),
                &signature.signature,
                &key.inner,
            )?;
            *counts.entry(*fingerprint).or_default() += 1;
        }
        ready &= input.partial_sigs.len() >= 2;
    }
    let outputs = tx
        .output
        .iter()
        .zip(&psbt.outputs)
        .map(|(output, metadata)| {
            let script: &ScriptBuf = &output.script_pubkey;
            let wallet_owned = wallet.is_mine(script.clone())
                || metadata.bip32_derivation.values().any(|(_, path)| {
                    branch_and_index(path.as_ref()).is_ok_and(|(branch, index)| {
                        wallet.peek_address(branch, index).address.script_pubkey() == *script
                    })
                });
            Output {
                destination: Address::from_script(script, wallet.network())
                    .map(|address| address.to_string())
                    .unwrap_or_else(|_| script.to_hex_string()),
                sats: output.value.to_sat(),
                wallet_owned,
            }
        })
        .collect();
    Ok(Review {
        txid: tx.compute_txid().to_string(),
        fee_sats: psbt.fee()?.to_sat(),
        outputs,
        inputs: psbt.inputs.len(),
        signers: counts
            .into_iter()
            .map(|(fingerprint, signed_inputs)| Signer {
                fingerprint: fingerprint.to_string(),
                signed_inputs,
            })
            .collect(),
        ready,
    })
}

pub fn sign(wallet: &Wallet, mut psbt: Psbt, key: &Xpriv) -> Result<Psbt> {
    let before = review(wallet, &psbt)?;
    let fingerprint = key.fingerprint(wallet.secp_ctx());
    ensure!(
        key.depth == 0 && key.network == crate::bitcoin::NetworkKind::Test,
        "expected a test-network master key"
    );
    ensure!(
        before
            .signers
            .iter()
            .any(|signer| signer.fingerprint == fingerprint.to_string()),
        "key is outside the wallet policy"
    );
    psbt.sign(key, wallet.secp_ctx())
        .map_err(|(_, errors)| anyhow!("could not sign PSBT: {errors:?}"))?;
    let after = review(wallet, &psbt)?;
    ensure!(
        after
            .signers
            .iter()
            .any(|signer| signer.fingerprint == fingerprint.to_string()
                && signer.signed_inputs == after.inputs),
        "key did not sign every input"
    );
    Ok(psbt)
}

pub fn combine(wallet: &Wallet, mut left: Psbt, right: Psbt) -> Result<Psbt> {
    review(wallet, &left)?;
    review(wallet, &right)?;
    left.combine(right)?;
    review(wallet, &left)?;
    Ok(left)
}
