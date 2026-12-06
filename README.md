# SignetVault

A 2-of-3 multisig PSBT coordinator for Bitcoin signet and regtest, built on
[BDK](https://bitcoindevkit.org). Three keys, any two can spend. SignetVault creates the transaction, collects the
signatures, combines them and broadcasts, and warns about privacy leaks along the way.

Signet and regtest only. It refuses mainnet. No real funds.

## What it will do

- A 2-of-3 descriptor wallet (`wsh(sortedmulti(...))`, later Taproot)
- PSBT create, sign, combine, finalize and broadcast
- Branch-and-bound coin selection, RBF and CPFP fee bumping
- Privacy warnings from real signet data: address reuse, common-input ownership, change detection
- An Axum API and a React UI

## Status

Not started. Milestones:

| Milestone | Scope | Due |
|---|---|---|
| M1 MVP | Create the wallet, receive, sign and broadcast one PSBT on signet | 2027-02-15 |
| M2 | Full 2-of-3 PSBT flow across three signers, Axum API | |
| M3 | Coin selection, RBF and CPFP fee bumping | |
| M4 | Privacy analysis, React UI, regtest tests in CI | |

## Stack

Rust, BDK, Bitcoin Core (signet and regtest), Axum, React and TypeScript.

## License

MIT.
