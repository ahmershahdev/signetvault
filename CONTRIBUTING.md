# Contributing

Read [AGENTS.md](AGENTS.md) and the [Code of Conduct](CODE_OF_CONDUCT.md).
Create a branch from `main` and keep each pull request focused on one milestone
item. Use small, independently reviewable commits with short, imperative
messages. Add tests
for each behavior change. Comments should explain only non-obvious decisions,
such as a consensus quirk or why a BIP requirement matters.

Before opening a pull request, run the workspace checks.

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
npm --prefix web test
npm --prefix web run build
```

The [verification instructions](README.md#verification) cover the Bitcoin Core
integration test and its `bitcoind` dependency.

Use generated test keys and signet or regtest for integration checks. Never commit
wallet databases, credentials, PSBTs containing private information, or signer
keys. See the [security policy](SECURITY.md) for private disclosure.
