use std::{
    net::TcpListener,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use bdk_bitcoind_rpc::bitcoincore_rpc::{Auth, Client, RpcApi};
use signetvault_cli::{ActivityStatus, BumpKind, Chain, ChainArgs, Store};
use signetvault_core::{
    KeychainKind, Wallet,
    bitcoin::{Address, Amount, Network, ScriptBuf},
    build_payment, descriptors, fees, finalize, generate_key, privacy, psbt,
};

struct RegtestNode {
    child: Child,
    data: tempfile::TempDir,
}

impl Drop for RegtestNode {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl RegtestNode {
    fn start() -> Result<(Self, Client, ChainArgs)> {
        let data = tempfile::tempdir()?;
        let port = TcpListener::bind(("127.0.0.1", 0))?.local_addr()?.port();
        let executable = std::env::var_os("BITCOIND_EXE").unwrap_or_else(|| "bitcoind".into());
        let child = Command::new(executable)
            .args(["-regtest", "-listen=0", "-networkactive=0"])
            .arg(format!("-datadir={}", data.path().display()))
            .arg(format!("-rpcport={port}"))
            .stdout(Stdio::null())
            .spawn()
            .context("could not start Bitcoin Core. Set BITCOIND_EXE or add bitcoind to PATH")?;
        let mut node = Self { child, data };
        let rpc_url = format!("http://127.0.0.1:{port}");
        let cookie = node.data.path().join("regtest").join(".cookie");
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            if let Some(status) = node.child.try_wait()? {
                bail!("Bitcoin Core exited during startup with {status}");
            }
            if let Ok(client) = Client::new(&rpc_url, Auth::CookieFile(cookie.clone()))
                && client.get_block_count().is_ok()
            {
                let args = ChainArgs {
                    rpc_url: Some(rpc_url),
                    rpc_cookie: Some(cookie),
                };
                return Ok((node, client, args));
            }
            ensure!(Instant::now() < deadline, "Bitcoin Core RPC did not start");
            thread::sleep(Duration::from_millis(100));
        }
    }
}

#[test]
#[ignore = "requires Bitcoin Core in PATH or BITCOIND_EXE"]
fn coordinator_and_fee_bumps() -> Result<()> {
    let (_node, rpc, args) = RegtestNode::start()?;
    assert!(Chain::connect(Network::Bitcoin, &args).is_err());
    assert!(Chain::connect(Network::Signet, &args).is_err());
    let network = Network::Regtest;
    let chain = Chain::connect(network, &args)?;
    assert_eq!(
        chain.estimate(6).unwrap_err().to_string(),
        "node has insufficient data for a fee estimate"
    );
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("vault.sqlite");
    let (a, first) = generate_key(network)?;
    let (b, second) = generate_key(network)?;
    let (c, third) = generate_key(network)?;
    let public = [first, second, third];
    let mut store = Store::init(&path, network, public)?;
    let receive = store
        .receive()?
        .parse::<Address<_>>()?
        .require_network(network)?;
    let [external, internal] = descriptors(network, public)?;
    let offline = Wallet::create(external, internal)
        .network(network)
        .create_wallet_no_persist()?;

    let miner = Address::p2wsh(&ScriptBuf::from_bytes(vec![0x51]), network);
    let recipient = Address::p2wsh(&ScriptBuf::from_bytes(vec![0x52, 0x75, 0x51]), network);
    rpc.generate_to_address(2, &receive)
        .context("fund the regtest vault")?;
    for blocks in [20, 20, 20, 20, 21] {
        rpc.generate_to_address(blocks, &miner)
            .context("mature the regtest funding")?;
    }
    let height = u32::try_from(rpc.get_block_count().context("read the regtest tip")?)?;
    chain.sync(&mut store).context("sync the funded vault")?;
    assert_eq!(store.status().height, height);
    assert_eq!(store.status().confirmed_sats, 10_000_000_000);
    let mut restored =
        Store::restore(&dir.path().join("restored.sqlite"), network, store.backup())?;
    assert_eq!(
        restored
            .wallet
            .peek_address(KeychainKind::External, 0)
            .address,
        receive
    );
    chain
        .sync(&mut restored)
        .context("sync the recovered vault")?;
    assert_eq!(
        restored.status().confirmed_sats,
        store.status().confirmed_sats
    );
    assert_eq!(
        restored.wallet.transactions().count(),
        store.wallet.transactions().count()
    );
    assert!(
        privacy::analyze(&store.wallet)
            .findings
            .iter()
            .any(|finding| finding.kind == "Address reuse")
    );

    drop(store);
    let mut store = Store::open(&path, network)?;
    assert_eq!(store.status().height, height);
    assert_ne!(store.receive()?, receive.to_string());
    assert!(build_payment(&mut store.wallet, &recipient.to_string(), 1, 2).is_err());
    assert!(build_payment(&mut store.wallet, &recipient.to_string(), 11_000_000_000, 2).is_err());
    let dust_change = build_payment(&mut store.wallet, &recipient.to_string(), 4_999_999_650, 2)?;
    assert_eq!(dust_change.unsigned_tx.input.len(), 1);
    assert_eq!(dust_change.unsigned_tx.output.len(), 1);

    let draft = build_payment(&mut store.wallet, &recipient.to_string(), 6_000_000_000, 2)?;
    assert_eq!(draft.inputs.len(), 2);
    store.persist()?;
    assert!(finalize(&store.wallet, draft.clone()).is_err());
    let first = psbt::sign(&offline, draft.clone(), &a)?;
    let second = psbt::sign(&offline, draft.clone(), &b)?;
    let third = psbt::sign(&offline, draft.clone(), &c)?;
    assert!(!psbt::review(&store.wallet, &first)?.ready);
    let mut wrong_origin = draft.clone();
    wrong_origin.inputs[0].bip32_derivation.clear();
    assert!(psbt::sign(&offline, wrong_origin, &a).is_err());
    let mut altered_recipient = first.clone();
    altered_recipient.unsigned_tx.output[0].value -= Amount::from_sat(1);
    assert!(psbt::review(&offline, &altered_recipient).is_err());
    for (left, right) in [(&first, &second), (&second, &third), (&third, &first)] {
        let combined = psbt::combine(&store.wallet, left.clone(), right.clone())?;
        let reversed = psbt::combine(&store.wallet, right.clone(), left.clone())?;
        assert_eq!(combined, reversed);
        assert!(psbt::review(&store.wallet, &combined)?.ready);
        assert_eq!(finalize(&store.wallet, combined)?.input.len(), 2);
    }
    let combined = psbt::combine(&store.wallet, second, first)?;
    let original = store
        .broadcast_recorded(&chain, combined)
        .context("broadcast the original payment")?;
    let submitted = store
        .activity()?
        .into_iter()
        .find(|entry| entry.id == original)
        .context("missing submission")?;
    assert_eq!(submitted.status, ActivityStatus::Submitted);
    assert_eq!(submitted.verified_approvals.len(), 2);
    chain.sync(&mut store)?;
    let report = privacy::analyze(&store.wallet);
    for kind in ["Common-input ownership", "Likely change", "Round amount"] {
        assert!(
            report.findings.iter().any(|finding| finding.kind == kind),
            "missing {kind}"
        );
    }

    let replacement = fees::rbf(&mut store.wallet, original, 8)?;
    assert!(replacement.fee()? > draft.fee()?);
    assert!(replacement.unsigned_tx.output.iter().any(|output| {
        output.script_pubkey == recipient.script_pubkey() && output.value.to_sat() == 6_000_000_000
    }));
    let replacement = psbt::sign(&offline, psbt::sign(&offline, replacement, &a)?, &c)?;
    store.record_fee_bump(&replacement, BumpKind::Rbf, original)?;
    let replacement = store
        .broadcast_recorded(&chain, replacement)
        .context("broadcast the RBF replacement")?;
    chain.sync(&mut store)?;
    assert!(fees::cpfp(&mut store.wallet, replacement, 20_000_000).is_err());

    let parent = store
        .wallet
        .get_tx(replacement)
        .context("missing replacement")?
        .tx_node
        .tx;
    let parent_fee = store.wallet.calculate_fee(&parent)?;
    let child = fees::cpfp(&mut store.wallet, replacement, 15)?;
    assert_eq!(child.unsigned_tx.input[0].previous_output.txid, replacement);
    assert_eq!(child.unsigned_tx.output.len(), 1);
    assert!(
        store
            .wallet
            .is_mine(child.unsigned_tx.output[0].script_pubkey.clone())
    );
    let child = psbt::sign(&offline, psbt::sign(&offline, child, &b)?, &c)?;
    let child_fee = child.fee()?;
    let child_tx = finalize(&store.wallet, child.clone())?;
    ensure!(
        (parent_fee + child_fee).to_sat() >= 15 * (parent.vsize() + child_tx.vsize()) as u64,
        "package below requested rate"
    );
    store.record_fee_bump(&child, BumpKind::Cpfp, replacement)?;
    let child = store
        .broadcast_recorded(&chain, child)
        .context("broadcast the CPFP child")?;
    rpc.generate_to_address(1, &miner)?;
    chain.sync(&mut store)?;
    drop(store);
    let mut store = Store::open(&path, network)?;
    let activity = store.activity()?;
    let original_entry = activity
        .iter()
        .find(|entry| entry.id == original)
        .context("missing replaced payment")?;
    assert_eq!(original_entry.status, ActivityStatus::Replaced);
    assert_eq!(original_entry.replaced_by, Some(replacement));
    let child_entry = activity
        .iter()
        .find(|entry| entry.id == child)
        .context("missing fee child")?;
    assert_eq!(child_entry.status, ActivityStatus::Confirmed);
    assert!(child_entry.confirmations > 0);
    assert_eq!(
        child_entry.fee_bump.context("missing child link")?.parent,
        replacement
    );
    assert!(
        store
            .wallet
            .get_tx(child)
            .context("missing child")?
            .chain_position
            .is_confirmed()
    );
    assert!(fees::rbf(&mut store.wallet, replacement, 30).is_err());
    assert!(fees::cpfp(&mut store.wallet, replacement, 30).is_err());
    assert_eq!(
        offline.peek_address(KeychainKind::External, 0).address,
        receive
    );
    Ok(())
}
