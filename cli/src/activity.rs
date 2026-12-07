use std::{
    collections::BTreeMap,
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::Result;
use bdk_wallet::chain::ChainPosition;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use signetvault_core::{
    bitcoin::{Psbt, Txid},
    finalize, psbt,
};

use crate::{Chain, Store};

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BumpKind {
    Rbf,
    Cpfp,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
pub struct FeeLink {
    pub kind: BumpKind,
    pub parent: Txid,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Approval {
    pub fingerprint: String,
    pub signed_inputs: usize,
}

#[derive(Deserialize, Serialize)]
struct Submission {
    sent_sats: u64,
    received_sats: u64,
    fee_sats: u64,
    verified_approvals: Vec<Approval>,
    time: u64,
}

#[derive(Default)]
struct Record {
    link: Option<FeeLink>,
    submission: Option<Submission>,
    accepted: bool,
}

#[derive(Serialize)]
pub struct Activity {
    pub id: Txid,
    pub status: ActivityStatus,
    pub confirmations: u32,
    pub timestamp: Option<u64>,
    pub sent_sats: u64,
    pub received_sats: u64,
    pub fee_sats: Option<u64>,
    pub verified_approvals: Vec<Approval>,
    pub fee_bump: Option<FeeLink>,
    pub replaced_by: Option<Txid>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivityStatus {
    Confirmed,
    Pending,
    Submitted,
    Replaced,
    Inactive,
}

impl Store {
    fn activity_table(&self) -> Result<()> {
        self.db.execute_batch(
            "CREATE TABLE IF NOT EXISTS signetvault_activity (
                txid TEXT PRIMARY KEY,
                link TEXT,
                submission TEXT,
                accepted INTEGER NOT NULL DEFAULT 0
            )",
        )?;
        Ok(())
    }

    pub fn record_fee_bump(&self, draft: &Psbt, kind: BumpKind, parent: Txid) -> Result<()> {
        self.activity_table()?;
        self.db.execute(
            "INSERT INTO signetvault_activity(txid, link) VALUES (?1, ?2)
             ON CONFLICT(txid) DO UPDATE SET link = excluded.link",
            params![
                draft.unsigned_tx.compute_txid().to_string(),
                serde_json::to_string(&FeeLink { kind, parent })?
            ],
        )?;
        Ok(())
    }

    pub fn broadcast_recorded(&self, chain: &Chain, package: Psbt) -> Result<Txid> {
        let review = psbt::review(&self.wallet, &package)?;
        let tx = finalize(&self.wallet, package)?;
        let id = tx.compute_txid();
        let (sent, received) = self.wallet.sent_and_received(&tx);
        let submission = Submission {
            sent_sats: sent.to_sat(),
            received_sats: received.to_sat(),
            fee_sats: review.fee_sats,
            verified_approvals: review
                .signers
                .into_iter()
                .filter(|signer| signer.signed_inputs > 0)
                .map(|signer| Approval {
                    fingerprint: signer.fingerprint,
                    signed_inputs: signer.signed_inputs,
                })
                .collect(),
            time: SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
        };
        self.activity_table()?;
        self.db.execute(
            "INSERT INTO signetvault_activity(txid, submission) VALUES (?1, ?2)
             ON CONFLICT(txid) DO UPDATE SET submission = excluded.submission
             WHERE signetvault_activity.accepted = 0",
            params![id.to_string(), serde_json::to_string(&submission)?],
        )?;
        chain.submit(&self.wallet, &tx)?;
        self.db.execute(
            "UPDATE signetvault_activity SET accepted = 1 WHERE txid = ?1",
            [id.to_string()],
        )?;
        Ok(id)
    }

    pub fn activity(&self) -> Result<Vec<Activity>> {
        self.activity_table()?;
        let mut query = self
            .db
            .prepare("SELECT txid, link, submission, accepted FROM signetvault_activity")?;
        let mut metadata = BTreeMap::<Txid, Record>::new();
        let rows = query.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, bool>(3)?,
            ))
        })?;
        for row in rows {
            let (txid, link, submission, accepted) = row?;
            metadata.insert(
                txid.parse()?,
                Record {
                    link: link.as_deref().map(serde_json::from_str).transpose()?,
                    submission: submission
                        .as_deref()
                        .map(serde_json::from_str)
                        .transpose()?,
                    accepted,
                },
            );
        }
        let wallet = &self.wallet;
        let chain_entries: BTreeMap<_, _> = wallet
            .transactions()
            .map(|item| (item.tx_node.txid, item))
            .collect();
        let mut replaced = BTreeMap::new();
        for (id, record) in &metadata {
            if let Some(link) = record.link.filter(|link| link.kind == BumpKind::Rbf) {
                let on_chain = chain_entries.contains_key(id);
                if on_chain || record.accepted {
                    let candidate = (
                        on_chain,
                        record.submission.as_ref().map(|submission| submission.time),
                        *id,
                    );
                    let preferred = replaced.entry(link.parent).or_insert(candidate);
                    *preferred = (*preferred).max(candidate);
                }
            }
        }
        let tip = wallet.latest_checkpoint().height();
        let mut result = Vec::new();
        for (id, item) in chain_entries {
            let Record {
                link, submission, ..
            } = metadata.remove(&id).unwrap_or_default();
            let (sent, received) = wallet.sent_and_received(&item.tx_node.tx);
            let (status, timestamp, confirmations) = match item.chain_position {
                ChainPosition::Confirmed { anchor, .. } => (
                    ActivityStatus::Confirmed,
                    Some(anchor.confirmation_time),
                    tip.saturating_sub(anchor.block_id.height) + 1,
                ),
                ChainPosition::Unconfirmed { last_seen, .. } => {
                    (ActivityStatus::Pending, last_seen, 0)
                }
            };
            result.push(Activity {
                id,
                status,
                confirmations,
                timestamp,
                sent_sats: sent.to_sat(),
                received_sats: received.to_sat(),
                fee_sats: wallet
                    .calculate_fee(&item.tx_node.tx)
                    .ok()
                    .map(|fee| fee.to_sat()),
                verified_approvals: submission
                    .map(|entry| entry.verified_approvals)
                    .unwrap_or_default(),
                fee_bump: link,
                replaced_by: replaced.get(&id).map(|candidate| candidate.2),
            });
        }
        for (
            id,
            Record {
                link,
                submission,
                accepted,
            },
        ) in metadata
        {
            let Some(entry) = submission.filter(|_| accepted || replaced.contains_key(&id)) else {
                continue;
            };
            let replaced_by = replaced.get(&id).map(|candidate| candidate.2);
            let status = if replaced_by.is_some() {
                ActivityStatus::Replaced
            } else if wallet.tx_graph().get_tx(id).is_some() {
                ActivityStatus::Inactive
            } else {
                ActivityStatus::Submitted
            };
            result.push(Activity {
                id,
                status,
                confirmations: 0,
                timestamp: Some(entry.time),
                sent_sats: entry.sent_sats,
                received_sats: entry.received_sats,
                fee_sats: Some(entry.fee_sats),
                verified_approvals: entry.verified_approvals,
                fee_bump: link,
                replaced_by,
            });
        }
        result.sort_by(|left, right| {
            right
                .timestamp
                .cmp(&left.timestamp)
                .then_with(|| left.id.cmp(&right.id))
        });
        Ok(result)
    }
}
