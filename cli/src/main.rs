use std::{
    io::{self, IsTerminal, Write},
    path::PathBuf,
};

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use signetvault_cli::{Chain, ChainArgs, Store, read_psbt, write_new};
use signetvault_core::{
    bitcoin::{
        Network, Txid,
        bip32::{Xpriv, Xpub},
        consensus,
    },
    build_payment, finalize, generate_key, psbt,
};

#[derive(Parser)]
#[command(version, about = "2-of-3 multisig coordinator for signet and regtest")]
struct Args {
    #[arg(long, global = true, default_value = "signet")]
    network: Network,
    #[arg(long, global = true, default_value = "signetvault.sqlite")]
    wallet: PathBuf,
    #[command(flatten)]
    chain: ChainArgs,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    Keygen {
        key: PathBuf,
    },
    Init {
        first: Xpub,
        second: Xpub,
        third: Xpub,
    },
    Receive,
    Status,
    Sync,
    Build {
        address: String,
        sats: u64,
        sat_vb: u64,
        output: PathBuf,
    },
    Review {
        input: PathBuf,
    },
    Sign {
        input: PathBuf,
        key: PathBuf,
        output: PathBuf,
        #[arg(long)]
        yes: bool,
    },
    Combine {
        first: PathBuf,
        second: PathBuf,
        output: PathBuf,
    },
    Finalize {
        input: PathBuf,
    },
    Broadcast {
        input: PathBuf,
    },
    Estimate {
        blocks: u16,
    },
    Rbf {
        txid: Txid,
        sat_vb: u64,
        output: PathBuf,
    },
    Cpfp {
        txid: Txid,
        sat_vb: u64,
        output: PathBuf,
    },
    Privacy,
}

fn main() -> Result<()> {
    let args = Args::parse();
    match args.command {
        Command::Keygen { key } => {
            let (secret, public) = generate_key(args.network)?;
            write_new(&key, &secret.to_string())?;
            println!("{public}");
            return Ok(());
        }
        Command::Init {
            first,
            second,
            third,
        } => {
            Store::init(&args.wallet, args.network, [first, second, third])?;
            return Ok(());
        }
        Command::Estimate { blocks } => {
            println!(
                "{}",
                Chain::connect(args.network, &args.chain)?.estimate(blocks)?
            );
            return Ok(());
        }
        _ => {}
    }

    let mut store = Store::open(&args.wallet, args.network)?;
    match args.command {
        Command::Receive => println!("{}", store.receive()?),
        Command::Status => println!("{}", serde_json::to_string_pretty(&store.status())?),
        Command::Sync => {
            Chain::connect(args.network, &args.chain)?.sync(&mut store)?;
            println!("{}", serde_json::to_string_pretty(&store.status())?);
        }
        Command::Build {
            address,
            sats,
            sat_vb,
            output,
        } => {
            let unsigned = build_payment(&mut store.wallet, &address, sats, sat_vb)?;
            store.persist()?;
            write_new(&output, &unsigned.to_string())?;
        }
        Command::Review { input } => {
            println!(
                "{}",
                serde_json::to_string_pretty(&psbt::review(&store.wallet, &read_psbt(&input)?)?)?
            );
        }
        Command::Sign {
            input,
            key,
            output,
            yes,
        } => {
            let unsigned = read_psbt(&input)?;
            if !yes {
                ensure!(
                    io::stdin().is_terminal(),
                    "review the PSBT and pass --yes for noninteractive signing"
                );
                println!(
                    "{}",
                    serde_json::to_string_pretty(&psbt::review(&store.wallet, &unsigned)?)?
                );
                print!("Sign this transaction? Type yes to confirm: ");
                io::stdout().flush()?;
                let mut response = String::new();
                io::stdin().read_line(&mut response)?;
                ensure!(response.trim() == "yes", "signing cancelled");
            }
            let secret = std::fs::read_to_string(key)?
                .trim()
                .parse::<Xpriv>()
                .ok()
                .context("invalid signer key file")?;
            let signed = psbt::sign(&store.wallet, unsigned, &secret)?;
            write_new(&output, &signed.to_string())?;
        }
        Command::Combine {
            first,
            second,
            output,
        } => {
            let combined = psbt::combine(&store.wallet, read_psbt(&first)?, read_psbt(&second)?)?;
            write_new(&output, &combined.to_string())?;
        }
        Command::Finalize { input } => {
            let tx = finalize(&store.wallet, read_psbt(&input)?)?;
            println!("{}", consensus::encode::serialize_hex(&tx));
        }
        Command::Broadcast { input } => {
            let txid = Chain::connect(args.network, &args.chain)?
                .broadcast(&store.wallet, read_psbt(&input)?)?;
            println!("{txid}");
        }
        Command::Rbf {
            txid,
            sat_vb,
            output,
        } => {
            let unsigned = signetvault_core::fees::rbf(&mut store.wallet, txid, sat_vb)?;
            store.persist()?;
            write_new(&output, &unsigned.to_string())?;
        }
        Command::Cpfp {
            txid,
            sat_vb,
            output,
        } => {
            let unsigned = signetvault_core::fees::cpfp(&mut store.wallet, txid, sat_vb)?;
            store.persist()?;
            write_new(&output, &unsigned.to_string())?;
        }
        Command::Privacy => println!(
            "{}",
            serde_json::to_string_pretty(&signetvault_core::privacy::analyze(&store.wallet))?
        ),
        Command::Keygen { .. } | Command::Init { .. } | Command::Estimate { .. } => unreachable!(),
    }
    Ok(())
}
