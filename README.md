# SignetVault

SignetVault coordinates 2-of-3 native SegWit multisig payments on Bitcoin signet
and regtest. BDK manages the public descriptor wallet. Three independent signers
keep their own keys and exchange Base64 PSBTs with a coordinator. Any two can
authorize a spend.

| Component | Responsibilities |
| --- | --- |
| `core` | Descriptor policy, coin selection, PSBT validation, signing, fee bumps, and privacy analysis |
| `cli` | Offline signer, wallet persistence, and Bitcoin Core or Esplora synchronization |
| `api` | Loopback-only Axum coordinator |
| `web` | React dashboard for wallet setup, payments, signatures, fee bumps, and privacy findings |

## Run the dashboard

Start a funded local regtest demo with `npm --prefix web run demo`. The command
builds the dashboard and Rust binaries, starts Bitcoin Core, and prints a
loopback URL and two signed sample PSBT files. Put `bitcoind` on your `PATH` or
set `BITCOIND_EXE` to its absolute path. Use Ctrl+C to stop the demo.
To reuse an existing dashboard build, run `npm --prefix web run demo -- --reuse-web`.

Use stable Rust and Node.js 22. From the repository root, build the frontend and
start the API.

```sh
npm --prefix web ci
npm --prefix web run build
cargo run -p signetvault-api
```

Open <http://127.0.0.1:3000>. Create one key per signer with the CLI and enter the
three printed public keys during setup. The dashboard and CLI share
`signetvault.sqlite` by default. Use `--wallet` to select a different database.

## Coordinate a payment

Install or run the CLI with `cargo install --path cli --locked` or
`cargo run -p signetvault-cli --`. On each signer’s own machine, run
`signetvault keygen signer.key` and exchange the printed public key. Run the
following on the coordinator with the agreed three keys in the same order.

```sh
signetvault init TPUB_A TPUB_B TPUB_C
signetvault receive
```

Fund that address with signet coins, then sync and build the payment.

```sh
signetvault sync
signetvault status
signetvault estimate 6
signetvault build RECIPIENT_ADDRESS 10000 2 draft.psbt
```

Send `draft.psbt` to two signers. Each signer initializes an independent database using the same
three public keys and reviews the transaction locally. The PSBT includes the
previous transactions and derivation data needed to sign offline.

```sh
signetvault init TPUB_A TPUB_B TPUB_C
signetvault review draft.psbt
signetvault sign draft.psbt signer.key signed.psbt
```

Collect the two signed PSBTs, then combine, review, finalize, and broadcast.

```sh
signetvault combine signed-a.psbt signed-b.psbt combined.psbt
signetvault review combined.psbt
signetvault finalize combined.psbt
signetvault broadcast combined.psbt
signetvault sync
signetvault privacy
```

`review` reports recipients, wallet outputs, fees, and verified signatures for
each input. `finalize` emits raw transaction hex. `broadcast` takes the combined
PSBT and validates it again before submitting the finalized transaction.

## Transaction history

Open **History** in the dashboard or run `signetvault history`. Sync to update
confirmations. Transactions submitted through SignetVault include the signer
fingerprints verified during PSBT review and links to the RBF replacement or
CPFP parent. Existing transactions appear after sync with whatever information
the chain source provides.

## Back up and recover a vault

Use **Export backup** on the wallet overview, or run
`signetvault backup vault-descriptors.json`. The JSON contains the two public
descriptors, their network, and the highest revealed address on each keychain.
Save it again as you reveal addresses.

Use **Import backup** during setup or restore to a fresh wallet database and
then sync to rebuild chain history.

```sh
signetvault --wallet restored.sqlite restore vault-descriptors.json
signetvault --wallet restored.sqlite sync
```

Store private signer keys separately. A descriptor backup restores the public
wallet policy, address progress, and chain history after sync. Keep the original
wallet database to preserve submission and signer-approval records.

## HTTP API

The local coordinator serves JSON under `/api`. POST requests use
`Content-Type: application/json`. Send Base64 PSBTs to the coordinator to review
and combine signatures.

| Method | Path | JSON body |
| --- | --- | --- |
| GET | `/api/status`, `/api/privacy` | |
| GET | `/api/history`, `/api/backup` | |
| POST | `/api/init` | `{"keys":["TPUB_A","TPUB_B","TPUB_C"]}` |
| POST | `/api/restore` | Descriptor backup JSON |
| POST | `/api/receive`, `/api/sync` | `{}` |
| POST | `/api/build` | `{"address":"ADDRESS","sats":10000,"sat_vb":2}` |
| POST | `/api/review`, `/api/finalize`, `/api/broadcast` | `{"psbt":"BASE64"}` |
| POST | `/api/combine` | `{"first":"BASE64_A","second":"BASE64_B"}` |
| POST | `/api/estimate` | `{"blocks":6}` |
| POST | `/api/rbf`, `/api/cpfp` | `{"txid":"PARENT_TXID","sat_vb":8}` |

Sign through the CLI or start a loopback-only signer API on the signer’s own
machine with its own wallet database and key file.

```sh
cargo run -p signetvault-api -- --bind 127.0.0.1:3001 --wallet signer.sqlite --signer-key signer.key
```

In signer mode, `POST /api/keygen` takes `{}` and returns the public key after
creating its private key file. Initialize the signer’s public wallet with
`/api/init`, then review the Base64 PSBT using `/api/review`. Send
`{"psbt":"BASE64","approved_txid":"REVIEWED_TXID"}` to `POST /api/sign`.
Use the coordinator for synchronization and broadcast.

## Chain sources and fees

The default chain source is the public Blockstream signet Esplora endpoint. When you
sync against it, the service sees the wallet scripts being queried. Use a local
Bitcoin Core node with cookie authentication to keep those queries local.
For regtest, start `bitcoind -regtest` and configure both the CLI and API with
`--network regtest --rpc-url http://127.0.0.1:18443 --rpc-cookie PATH_TO_REGTEST_COOKIE`.
For signet Core, use `--network signet` and your node’s RPC port and cookie.
The wallet checks its network against the chain source before syncing or
broadcasting. Signet and testnet share address encodings, so verify the
recipient’s intended network.

Normal payments use BDK branch-and-bound coin selection with a single random
draw fallback. Estimate rates with `estimate BLOCKS`. After syncing an
unconfirmed payment, use `rbf TXID SAT_PER_VB replacement.psbt` to replace it, or
`cpfp TXID SAT_PER_VB child.psbt` to spend an unconfirmed wallet output at a
target package fee rate. Sign and broadcast the resulting PSBT through the
same coordinator flow.

Privacy reports analyze synced wallet history for address reuse, common-input
ownership, likely change, and round amounts. These observations can be
ambiguous, especially for collaboratively built transactions.

## Verification

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo test --workspace --locked --test regtest -- --ignored
npm --prefix web test
npm --prefix web run build
```

The regtest suite starts its own Bitcoin Core node. Put `bitcoind` on your
`PATH` or set `BITCOIND_EXE` to an absolute path to the executable.

## Project policies

Signet and regtest are supported. Keep mainnet keys, real funds, and private
signer material outside the coordinator.

[MIT License](LICENSE) · [Contributing](CONTRIBUTING.md) ·
[Code of Conduct](CODE_OF_CONDUCT.md) · [Security](SECURITY.md)
