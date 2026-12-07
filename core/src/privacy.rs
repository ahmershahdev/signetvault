use std::collections::{BTreeMap, BTreeSet};

use bdk_wallet::chain::tx_graph::CanonicalTx;
use serde::Serialize;

use crate::{
    KeychainKind, Wallet,
    bitcoin::{Address, Transaction},
};

#[derive(Debug, Serialize)]
pub struct Report {
    pub transactions: usize,
    pub findings: Vec<Finding>,
}

#[derive(Debug, Serialize)]
pub struct Finding {
    pub kind: &'static str,
    pub detail: String,
    pub txids: Vec<String>,
}

pub fn analyze(wallet: &Wallet) -> Report {
    let graph = wallet.tx_graph();
    let mut reuse = BTreeMap::<_, (usize, BTreeSet<String>)>::new();
    let mut findings = Vec::new();
    let mut transactions = 0;
    for CanonicalTx { tx_node, .. } in wallet.transactions() {
        transactions += 1;
        let txid = tx_node.txid.to_string();
        let tx: &Transaction = &tx_node.tx;
        let owned_inputs = tx
            .input
            .iter()
            .filter(|input| {
                graph
                    .get_txout(input.previous_output)
                    .is_some_and(|output| wallet.is_mine(output.script_pubkey.clone()))
            })
            .count();
        if owned_inputs > 0 && tx.input.len() > 1 {
            findings.push(Finding {
                kind: "Common-input ownership",
                detail: format!("Observers may associate the {} inputs with one spender. Collaborative transactions can break this assumption.", tx.input.len()),
                txids: vec![txid.clone()],
            });
        }
        let owned_change = tx
            .output
            .iter()
            .enumerate()
            .filter(|(_, output)| {
                wallet
                    .derivation_of_spk(output.script_pubkey.clone())
                    .is_some_and(|(branch, _)| branch == KeychainKind::Internal)
            })
            .map(|(index, _)| index)
            .collect::<Vec<_>>();
        if owned_inputs > 0 && tx.output.len() > 1 && owned_change.len() == 1 {
            findings.push(Finding {
                kind: "Likely change",
                detail: format!(
                    "Output {} uses the wallet’s change keychain.",
                    owned_change[0]
                ),
                txids: vec![txid.clone()],
            });
        }
        for (index, output) in tx.output.iter().enumerate() {
            if wallet.is_mine(output.script_pubkey.clone()) {
                let (count, txids) = reuse.entry(output.script_pubkey.clone()).or_default();
                *count += 1;
                txids.insert(txid.clone());
            }
            let sats = output.value.to_sat();
            if !tx.is_coinbase()
                && tx.output.len() > 1
                && sats >= 10_000
                && sats.is_multiple_of(10_000)
            {
                findings.push(Finding {
                    kind: "Round amount",
                    detail: format!(
                        "Output {index} sends {sats} sats, which may look like a payment."
                    ),
                    txids: vec![txid.clone()],
                });
            }
        }
    }
    for (script, (count, txids)) in reuse {
        if count > 1 {
            let address = Address::from_script(&script, wallet.network())
                .map(|address| address.to_string())
                .unwrap_or_else(|_| script.to_hex_string());
            findings.push(Finding {
                kind: "Address reuse",
                detail: format!("{address} received {count} outputs."),
                txids: txids.into_iter().collect(),
            });
        }
    }
    Report {
        transactions,
        findings,
    }
}
