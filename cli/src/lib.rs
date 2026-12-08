mod activity;
mod backup;

pub use activity::{ActivityStatus, BumpKind};
pub use backup::DescriptorBackup;

use std::{
    fs::{File, OpenOptions},
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context, Result, ensure};
use bdk_bitcoind_rpc::{
    Emitter,
    bitcoincore_rpc::{Auth, Client, RpcApi},
};
use bdk_esplora::{
    EsploraExt,
    esplora_client::{self, BlockingClient},
};
use bdk_wallet::{PersistedWallet, rusqlite::Connection};
use clap::Args;
use serde::{Deserialize, Serialize};
use signetvault_core::{
    KeychainKind, Wallet,
    bitcoin::{
        Network, Psbt, Txid,
        bip32::{Xpriv, Xpub},
        blockdata::constants::genesis_block,
    },
    check_network, descriptors, finalize,
};

pub struct Store {
    pub wallet: PersistedWallet<Connection>,
    db: Connection,
    _lock: File,
}

impl Store {
    fn connect(path: &Path) -> Result<(File, Connection)> {
        let path = if path.exists() {
            path.canonicalize()?
        } else {
            path.to_owned()
        };
        let lock = OpenOptions::new()
            .write(true)
            .read(true)
            .create(true)
            .truncate(false)
            .open(path.with_added_extension("lock"))?;
        lock.lock()?;
        Ok((lock, Connection::open(path)?))
    }

    pub fn init(path: &Path, network: Network, keys: [Xpub; 3]) -> Result<Self> {
        let [external, internal] = descriptors(network, keys)?;
        let (_lock, mut db) = Self::connect(path)?;
        let wallet = Wallet::create(external, internal)
            .network(network)
            .create_wallet(&mut db)?;
        Ok(Self { wallet, db, _lock })
    }

    pub fn open(path: &Path, network: Network) -> Result<Self> {
        Self::try_open(path, network)?.context("wallet is not initialized")
    }

    pub fn try_open(path: &Path, network: Network) -> Result<Option<Self>> {
        check_network(network)?;
        if !path.is_file() {
            return Ok(None);
        }
        let (_lock, mut db) = Self::connect(path)?;
        let wallet = Wallet::load().check_network(network).load_wallet(&mut db)?;
        Ok(wallet.map(|wallet| Self { wallet, db, _lock }))
    }

    pub fn persist(&mut self) -> Result<()> {
        self.wallet.persist(&mut self.db)?;
        Ok(())
    }

    pub fn receive(&mut self) -> Result<String> {
        let address = self
            .wallet
            .reveal_next_address(KeychainKind::External)
            .address;
        self.persist()?;
        Ok(address.to_string())
    }

    pub fn status(&self) -> Status {
        let balance = self.wallet.balance();
        Status {
            network: self.wallet.network().to_string(),
            height: self.wallet.latest_checkpoint().height(),
            confirmed_sats: balance.confirmed.to_sat(),
            pending_sats: (balance.trusted_pending + balance.untrusted_pending).to_sat(),
            immature_sats: balance.immature.to_sat(),
            utxos: self.wallet.list_unspent().count(),
        }
    }
}

#[derive(Serialize)]
pub struct Status {
    pub network: String,
    pub height: u32,
    pub confirmed_sats: u64,
    pub pending_sats: u64,
    pub immature_sats: u64,
    pub utxos: usize,
}

#[derive(Clone, Args)]
pub struct ChainArgs {
    #[arg(long, env = "SIGNETVAULT_RPC_URL", requires = "rpc_cookie")]
    pub rpc_url: Option<String>,
    #[arg(long, env = "SIGNETVAULT_RPC_COOKIE", requires = "rpc_url")]
    pub rpc_cookie: Option<PathBuf>,
}

pub struct Chain {
    network: Network,
    backend: Backend,
}

enum Backend {
    Esplora(BlockingClient),
    Core(Arc<Client>),
}

#[derive(Deserialize)]
struct NodeInfo {
    chain: String,
}

impl Chain {
    pub fn connect(network: Network, args: &ChainArgs) -> Result<Self> {
        check_network(network)?;
        let backend = match (&args.rpc_url, &args.rpc_cookie) {
            (Some(url), Some(cookie)) => {
                let address = url
                    .strip_prefix("http://")
                    .unwrap_or(url)
                    .parse::<std::net::SocketAddr>()
                    .context("RPC URL must use a numeric loopback address and port")?;
                ensure!(
                    address.ip().is_loopback(),
                    "Bitcoin Core RPC must use a loopback address"
                );
                let client = Client::new(
                    &format!("http://{address}"),
                    Auth::CookieFile(cookie.clone()),
                )?;
                let info: NodeInfo = client.call("getblockchaininfo", &[])?;
                ensure!(
                    info.chain == network.to_string(),
                    "Bitcoin Core network mismatch"
                );
                Backend::Core(Arc::new(client))
            }
            (None, None) if network == Network::Signet => {
                let client = esplora_client::Builder::new("https://blockstream.info/signet/api")
                    .timeout(30)
                    .build_blocking();
                ensure!(
                    client.get_block_hash(0)? == genesis_block(network).block_hash(),
                    "Esplora network mismatch"
                );
                Backend::Esplora(client)
            }
            _ => anyhow::bail!("provide a local Bitcoin Core RPC URL and cookie for regtest"),
        };
        Ok(Self { network, backend })
    }

    pub fn sync(&self, store: &mut Store) -> Result<()> {
        ensure!(
            store.wallet.network() == self.network,
            "chain and wallet network mismatch"
        );
        match &self.backend {
            Backend::Esplora(client) => {
                let external = store.wallet.next_derivation_index(KeychainKind::External);
                let internal = store.wallet.next_derivation_index(KeychainKind::Internal);
                let gap = external.max(internal) as usize + 20;
                let request = store.wallet.start_full_scan();
                let update = client.full_scan(request, gap, 4)?;
                store.wallet.apply_update(update)?;
            }
            Backend::Core(client) => {
                let mut emitter = Emitter::new(
                    Arc::clone(client),
                    store.wallet.latest_checkpoint(),
                    0,
                    store
                        .wallet
                        .transactions()
                        .filter(|tx| tx.chain_position.is_unconfirmed()),
                );
                while let Some(event) = emitter.next_block()? {
                    store.wallet.apply_block_connected_to(
                        &event.block,
                        event.block_height(),
                        event.connected_to(),
                    )?;
                    store.persist()?;
                }
                let mempool = emitter.mempool()?;
                store.wallet.apply_unconfirmed_txs(mempool.update);
                store.wallet.apply_evicted_txs(mempool.evicted);
            }
        }
        store.persist()
    }

    pub fn broadcast(&self, wallet: &Wallet, psbt: Psbt) -> Result<Txid> {
        let tx = finalize(wallet, psbt)?;
        self.submit(wallet, &tx)?;
        Ok(tx.compute_txid())
    }

    fn submit(&self, wallet: &Wallet, tx: &signetvault_core::bitcoin::Transaction) -> Result<()> {
        ensure!(
            wallet.network() == self.network,
            "chain and wallet network mismatch"
        );
        match &self.backend {
            Backend::Esplora(client) => client.broadcast(tx)?,
            Backend::Core(client) => {
                client.send_raw_transaction(tx)?;
            }
        }
        Ok(())
    }

    pub fn estimate(&self, blocks: u16) -> Result<u64> {
        ensure!(
            (1..=1008).contains(&blocks),
            "confirmation target must be 1–1008 blocks"
        );
        let sats = match &self.backend {
            Backend::Esplora(client) => {
                let estimates = client.get_fee_estimates()?;
                let (_, rate) = estimates
                    .iter()
                    .min_by_key(|(target, _)| (target.abs_diff(blocks), **target))
                    .context("fee estimate unavailable")?;
                rate.ceil() as u64
            }
            Backend::Core(client) => client
                .estimate_smart_fee(blocks, None)?
                .fee_rate
                .context("node has insufficient data for a fee estimate")?
                .to_sat()
                .div_ceil(1000),
        };
        Ok(sats.max(1))
    }
}

pub fn read_psbt(path: &Path) -> Result<Psbt> {
    Ok(std::fs::read_to_string(path)?.trim().parse()?)
}

pub fn read_key(path: &Path) -> Result<Xpriv> {
    std::fs::read_to_string(path)?
        .trim()
        .parse()
        .ok()
        .context("invalid signer key file")
}

pub fn write_new(path: &Path, contents: &str) -> Result<()> {
    use std::io::Write;

    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut file = tempfile::Builder::new()
        .prefix(".signetvault-")
        .tempfile_in(parent)?;
    writeln!(file, "{contents}")?;
    file.as_file().sync_all()?;
    file.persist_noclobber(path).map_err(|error| error.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        thread,
        time::Duration,
    };

    use super::*;

    #[test]
    fn estimates_esplora_fees_for_valid_confirmation_targets() -> Result<()> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let client = esplora_client::Builder::new(&format!("http://{}", listener.local_addr()?))
            .timeout(5)
            .build_blocking();
        let chain = Chain {
            network: Network::Signet,
            backend: Backend::Esplora(client),
        };
        for blocks in [0, 1009] {
            assert_eq!(
                chain.estimate(blocks).unwrap_err().to_string(),
                "confirmation target must be 1–1008 blocks"
            );
        }

        let server = thread::spawn(move || -> Result<()> {
            let estimates = r#"{"2":2.4,"6":1.2,"1008":0.1}"#;
            for body in [estimates, estimates, estimates, estimates, "{}"] {
                let (mut stream, _) = listener.accept()?;
                stream.set_read_timeout(Some(Duration::from_secs(5)))?;
                let mut lines = BufReader::new(&mut stream).lines();
                assert_eq!(
                    lines.next().context("missing request line")??,
                    "GET /fee-estimates HTTP/1.1"
                );
                for line in lines {
                    if line?.is_empty() {
                        break;
                    }
                }
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )?;
            }
            Ok(())
        });

        assert_eq!(chain.estimate(6)?, 2);
        assert_eq!(chain.estimate(5)?, 2);
        assert_eq!(chain.estimate(4)?, 3);
        assert_eq!(chain.estimate(1008)?, 1);
        assert_eq!(
            chain.estimate(6).unwrap_err().to_string(),
            "fee estimate unavailable"
        );
        server.join().expect("Esplora fixture panicked")?;
        Ok(())
    }
}
