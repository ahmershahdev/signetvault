use std::process::Command;

use anyhow::{Result, ensure};

#[test]
fn initializes_from_public_keys_and_reopens() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let command = || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_signetvault"));
        command
            .current_dir(dir.path())
            .args(["--network", "regtest"]);
        command
    };
    let mut keys = Vec::new();
    for key in ["first.key", "second.key", "third.key"] {
        let output = command().args(["keygen", key]).output()?;
        ensure!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let public = String::from_utf8(output.stdout)?;
        assert!(public.starts_with("tpub"));
        assert!(std::fs::read_to_string(dir.path().join(key))?.starts_with("tprv"));
        keys.push(public.trim().to_owned());
    }
    let first_key = dir.path().join("first.key");
    let original = std::fs::read(&first_key)?;
    assert!(
        !command()
            .args(["keygen", "first.key"])
            .output()?
            .status
            .success()
    );
    assert_eq!(std::fs::read(first_key)?, original);
    let init = command().arg("init").args(&keys).output()?;
    ensure!(
        init.status.success(),
        "{}",
        String::from_utf8_lossy(&init.stderr)
    );
    let first = command().arg("receive").output()?;
    let second = command().arg("receive").output()?;
    assert!(first.status.success() && second.status.success());
    assert!(first.stdout.starts_with(b"bcrt1"));
    assert_ne!(first.stdout, second.stdout);
    assert!(
        !Command::new(env!("CARGO_BIN_EXE_signetvault"))
            .current_dir(dir.path())
            .args(["--network", "bitcoin", "keygen", "mainnet.key"])
            .output()?
            .status
            .success()
    );
    assert!(!dir.path().join("mainnet.key").exists());
    Ok(())
}
