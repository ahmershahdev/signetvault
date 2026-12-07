# Security policy

SignetVault supports signet and regtest only. Keep real funds and mainnet keys
outside this project. Store signer keys separately from the public wallet database
and review recipients, amounts, and fees before signing.

The dashboard and signer API bind to loopback. The security headers cover
browser framing, content loading, and cross-site requests. Local processes
running as your user can access loopback services and user-owned files, so
run signer mode on a trusted machine.

Wallet persistence currently depends on the SQLite version bundled by BDK's
rusqlite dependency. Track [RUSTSEC-2026-0459](https://rustsec.org/advisories/RUSTSEC-2026-0459.html)
until that dependency supports a patched bundled SQLite. Open only trusted
wallet databases. Recovery imports a public descriptor backup as JSON.

Report vulnerabilities privately through
[GitHub Security Advisories](https://github.com/ahmershahdev/signetvault/security/advisories/new).
Include the affected revision, impact, and steps to reproduce using test data.
Remove private keys, credentials, and personal information from reports.

The latest revision on the default branch receives security fixes.
