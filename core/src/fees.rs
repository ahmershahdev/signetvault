use anyhow::{Context, Result, ensure};

use crate::{
    KeychainKind, Wallet,
    bitcoin::{
        Amount, Psbt, Transaction, TxIn, TxOut, Txid, Witness, absolute::LockTime,
        transaction::Version,
    },
    check_network, fee_rate,
};

pub fn rbf(wallet: &mut Wallet, txid: Txid, sat_vb: u64) -> Result<Psbt> {
    check_network(wallet.network())?;
    let rate = fee_rate(sat_vb)?;
    let change = wallet
        .reveal_next_address(KeychainKind::Internal)
        .address
        .script_pubkey();
    let mut builder = wallet.build_fee_bump(txid)?;
    builder.drain_to(change).fee_rate(rate);
    Ok(builder.finish()?)
}

pub fn cpfp(wallet: &mut Wallet, txid: Txid, sat_vb: u64) -> Result<Psbt> {
    check_network(wallet.network())?;
    let rate = fee_rate(sat_vb)?;
    let parent = wallet
        .get_tx(txid)
        .context("parent is unknown. Synchronize the wallet first")?;
    ensure!(
        parent.chain_position.is_unconfirmed(),
        "parent is already confirmed"
    );
    let parent_fee = wallet
        .calculate_fee(&parent.tx_node.tx)
        .context("parent input values are unavailable")?;
    let parent_vbytes = parent.tx_node.tx.vsize() as u64;
    let output_script = wallet
        .reveal_next_address(KeychainKind::Internal)
        .address
        .script_pubkey();
    // A sorted 2-of-3 P2WSH spend has a CHECKMULTISIG dummy, two DER signatures, and a 105-byte script.
    let child = Transaction {
        version: Version::TWO,
        lock_time: LockTime::ZERO,
        input: vec![TxIn {
            witness: Witness::from_slice(&[&[][..], &[0; 73], &[0; 73], &[0; 105]]),
            ..TxIn::default()
        }],
        output: vec![TxOut {
            value: Amount::ZERO,
            script_pubkey: output_script.clone(),
        }],
    };
    let child_vbytes = child.vsize() as u64;
    let target = rate
        .fee_vb(parent_vbytes + child_vbytes)
        .context("package fee is out of range")?;
    let child_fee = target
        .checked_sub(parent_fee)
        .unwrap_or(Amount::ZERO)
        .max(Amount::from_sat(child_vbytes));
    let minimum = child_fee
        .checked_add(output_script.minimal_non_dust())
        .context("child fee is out of range")?;
    let outpoint = wallet
        .list_unspent()
        .filter(|utxo| utxo.outpoint.txid == txid && utxo.txout.value >= minimum)
        .max_by_key(|utxo| utxo.txout.value)
        .map(|utxo| utxo.outpoint)
        .context("parent has no unspent wallet output that can pay the child fee without dust")?;
    let mut builder = wallet.build_tx();
    builder
        .add_utxo(outpoint)?
        .manually_selected_only()
        .drain_to(output_script)
        .fee_absolute(child_fee);
    Ok(builder.finish()?)
}
