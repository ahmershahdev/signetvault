use std::{net::SocketAddr, path::PathBuf, sync::Arc};

use anyhow::{Context, ensure};
use axum::{
    Json, Router,
    extract::{Request, State},
    http::{HeaderValue, StatusCode, header, uri::Authority},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use clap::Parser;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use signetvault_cli::{BumpKind, Chain, ChainArgs, DescriptorBackup, Store, read_key, write_new};
use signetvault_core::{
    bitcoin::{Network, Psbt, Txid, bip32::Xpub, consensus},
    build_payment, check_network, fees, finalize, generate_key, privacy, psbt,
};
use tower_http::services::ServeDir;

#[derive(Parser)]
#[command(version, about = "Local SignetVault API and dashboard")]
struct Config {
    #[arg(long, default_value = "signet")]
    network: Network,
    #[arg(long, default_value = "signetvault.sqlite")]
    wallet: PathBuf,
    #[arg(long, default_value = "127.0.0.1:3000")]
    bind: SocketAddr,
    #[arg(long, default_value = "web/dist")]
    web: PathBuf,
    #[arg(long, conflicts_with_all = ["rpc_url", "rpc_cookie"])]
    signer_key: Option<PathBuf>,
    #[command(flatten)]
    chain: ChainArgs,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let config = Arc::new(Config::parse());
    check_network(config.network)?;
    ensure!(
        config.bind.ip().is_loopback(),
        "API must bind to a loopback interface"
    );
    let listener = tokio::net::TcpListener::bind(config.bind).await?;
    println!("SignetVault at http://{}", listener.local_addr()?);
    axum::serve(listener, router(config)).await?;
    Ok(())
}

fn router(config: Arc<Config>) -> Router {
    let common = Router::new()
        .route("/api/status", get(status))
        .route("/api/init", post(init))
        .route("/api/review", post(review));
    let app = if config.signer_key.is_some() {
        common
            .route("/api/keygen", post(keygen))
            .route("/api/sign", post(sign))
    } else {
        common
            .route("/api/privacy", get(privacy_report))
            .route("/api/history", get(history))
            .route("/api/backup", get(backup))
            .route("/api/restore", post(restore))
            .route("/api/receive", post(receive))
            .route("/api/sync", post(sync))
            .route("/api/build", post(build))
            .route("/api/combine", post(combine))
            .route("/api/finalize", post(finalize_psbt))
            .route("/api/broadcast", post(broadcast))
            .route("/api/estimate", post(estimate))
            .route("/api/rbf", post(rbf))
            .route("/api/cpfp", post(cpfp))
            .fallback_service(ServeDir::new(&config.web))
    };
    app.layer(middleware::from_fn(local_request))
        .with_state(config)
}

async fn local_request(request: Request, next: Next) -> Response {
    let headers = request.headers();
    let host = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<Authority>().ok());
    let allowed = host.as_ref().is_some_and(|host| {
        let name = host.host().trim_matches(['[', ']']);
        name == "localhost"
            || name
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    });
    let origin_allowed = headers.get(header::ORIGIN).is_none_or(|value| {
        value
            .to_str()
            .ok()
            .and_then(|origin| origin.strip_prefix("http://"))
            == host.as_ref().map(Authority::as_str)
    });
    let cross_site = headers
        .get("sec-fetch-site")
        .is_some_and(|site| site == "cross-site");
    if !allowed || !origin_allowed || cross_site {
        return StatusCode::FORBIDDEN.into_response();
    }
    let api_response = request.uri().path().starts_with("/api/");
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    if api_response {
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    headers.insert(
        "x-robots-tag",
        HeaderValue::from_static("noindex, nofollow"),
    );
    headers.insert(
        "content-security-policy",
        HeaderValue::from_static("default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; connect-src 'self'; font-src 'self'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'"),
    );
    response
}

struct ApiError(StatusCode, String);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

type ApiResult = Result<Json<Value>, ApiError>;

async fn run<T>(handler: impl FnOnce() -> anyhow::Result<T> + Send + 'static) -> ApiResult
where
    T: Serialize + Send + 'static,
{
    let response = tokio::task::spawn_blocking(move || {
        handler().and_then(|value| Ok(serde_json::to_value(value)?))
    })
    .await
    .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "request failed".into()))?
    .map_err(|error| ApiError(StatusCode::UNPROCESSABLE_ENTITY, error.to_string()))?;
    Ok(Json(response))
}

impl Config {
    fn store(&self) -> anyhow::Result<Store> {
        Store::open(&self.wallet, self.network)
    }

    fn chain(&self) -> anyhow::Result<Chain> {
        Chain::connect(self.network, &self.chain)
    }

    fn key_path(&self) -> anyhow::Result<&std::path::Path> {
        self.signer_key
            .as_deref()
            .context("signer mode is required")
    }
}

async fn status(State(config): State<Arc<Config>>) -> ApiResult {
    run(
        move || match Store::try_open(&config.wallet, config.network)? {
            Some(store) => Ok(json!({ "initialized": true, "wallet": store.status() })),
            None => Ok(json!({ "initialized": false, "network": config.network.to_string() })),
        },
    )
    .await
}

#[derive(Deserialize)]
struct Keys {
    keys: [Xpub; 3],
}

async fn init(State(config): State<Arc<Config>>, Json(request): Json<Keys>) -> ApiResult {
    run(move || Ok(Store::init(&config.wallet, config.network, request.keys)?.status())).await
}

#[derive(Deserialize)]
struct Empty {}

async fn keygen(State(config): State<Arc<Config>>, Json(_): Json<Empty>) -> ApiResult {
    run(move || {
        let (secret, public) = generate_key(config.network)?;
        write_new(config.key_path()?, &secret.to_string())?;
        Ok(json!({ "public_key": public }))
    })
    .await
}

async fn receive(State(config): State<Arc<Config>>, Json(_): Json<Empty>) -> ApiResult {
    run(move || Ok(json!({ "address": config.store()?.receive()? }))).await
}

async fn sync(State(config): State<Arc<Config>>, Json(_): Json<Empty>) -> ApiResult {
    run(move || {
        let mut store = config.store()?;
        config.chain()?.sync(&mut store)?;
        Ok(store.status())
    })
    .await
}

#[derive(Deserialize)]
struct Payment {
    address: String,
    sats: u64,
    sat_vb: u64,
}

async fn build(State(config): State<Arc<Config>>, Json(payment): Json<Payment>) -> ApiResult {
    run(move || {
        let mut store = config.store()?;
        let draft = build_payment(
            &mut store.wallet,
            &payment.address,
            payment.sats,
            payment.sat_vb,
        )?;
        store.persist()?;
        Ok(json!({ "psbt": draft.to_string() }))
    })
    .await
}

#[derive(Deserialize)]
struct Package {
    psbt: String,
}

#[derive(Deserialize)]
struct SignRequest {
    psbt: String,
    approved_txid: Txid,
}

async fn sign(State(config): State<Arc<Config>>, Json(request): Json<SignRequest>) -> ApiResult {
    run(move || {
        let package: Psbt = request.psbt.trim().parse()?;
        ensure!(
            package.unsigned_tx.compute_txid() == request.approved_txid,
            "approved transaction ID differs from PSBT"
        );
        let key = read_key(config.key_path()?)?;
        let signed = psbt::sign(&config.store()?.wallet, package, &key)?;
        Ok(json!({ "psbt": signed.to_string() }))
    })
    .await
}

async fn review(State(config): State<Arc<Config>>, Json(package): Json<Package>) -> ApiResult {
    run(move || psbt::review(&config.store()?.wallet, &package.psbt.trim().parse()?)).await
}

#[derive(Deserialize)]
struct Packages {
    first: String,
    second: String,
}

async fn combine(State(config): State<Arc<Config>>, Json(packages): Json<Packages>) -> ApiResult {
    run(move || {
        let psbt = psbt::combine(
            &config.store()?.wallet,
            packages.first.trim().parse()?,
            packages.second.trim().parse()?,
        )?;
        Ok(json!({ "psbt": psbt.to_string() }))
    })
    .await
}

async fn finalize_psbt(
    State(config): State<Arc<Config>>,
    Json(package): Json<Package>,
) -> ApiResult {
    run(move || {
        let tx = finalize(&config.store()?.wallet, package.psbt.trim().parse()?)?;
        Ok(json!({ "txid": tx.compute_txid(), "hex": consensus::encode::serialize_hex(&tx) }))
    })
    .await
}

async fn broadcast(State(config): State<Arc<Config>>, Json(package): Json<Package>) -> ApiResult {
    run(move || {
        let store = config.store()?;
        let txid = store.broadcast_recorded(&config.chain()?, package.psbt.trim().parse()?)?;
        Ok(json!({ "txid": txid }))
    })
    .await
}

#[derive(Deserialize)]
struct ConfirmationTarget {
    blocks: u16,
}

async fn estimate(
    State(config): State<Arc<Config>>,
    Json(target): Json<ConfirmationTarget>,
) -> ApiResult {
    run(move || Ok(json!({ "sat_vb": config.chain()?.estimate(target.blocks)? }))).await
}

#[derive(Deserialize)]
struct FeeBump {
    txid: Txid,
    sat_vb: u64,
}

async fn fee_bump(
    config: Arc<Config>,
    request: FeeBump,
    kind: BumpKind,
    draft: fn(&mut signetvault_core::Wallet, Txid, u64) -> anyhow::Result<Psbt>,
) -> ApiResult {
    run(move || {
        let mut store = config.store()?;
        let psbt = draft(&mut store.wallet, request.txid, request.sat_vb)?;
        store.persist()?;
        store.record_fee_bump(&psbt, kind, request.txid)?;
        Ok(json!({ "psbt": psbt.to_string() }))
    })
    .await
}

async fn rbf(State(config): State<Arc<Config>>, Json(request): Json<FeeBump>) -> ApiResult {
    fee_bump(config, request, BumpKind::Rbf, fees::rbf).await
}

async fn cpfp(State(config): State<Arc<Config>>, Json(request): Json<FeeBump>) -> ApiResult {
    fee_bump(config, request, BumpKind::Cpfp, fees::cpfp).await
}

async fn privacy_report(State(config): State<Arc<Config>>) -> ApiResult {
    run(move || Ok(privacy::analyze(&config.store()?.wallet))).await
}

async fn history(State(config): State<Arc<Config>>) -> ApiResult {
    run(move || config.store()?.activity()).await
}

async fn backup(State(config): State<Arc<Config>>) -> ApiResult {
    run(move || Ok(config.store()?.backup())).await
}

async fn restore(
    State(config): State<Arc<Config>>,
    Json(backup): Json<DescriptorBackup>,
) -> ApiResult {
    run(move || Ok(Store::restore(&config.wallet, config.network, backup)?.status())).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::{Body, to_bytes},
        http::Request,
    };
    use tower::ServiceExt;

    #[tokio::test]
    async fn local_responses_prevent_indexing_and_framing() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let app = router(Arc::new(Config {
            network: Network::Regtest,
            wallet: dir.path().join("vault.sqlite"),
            bind: "127.0.0.1:3000".parse()?,
            web: dir.path().to_owned(),
            signer_key: None,
            chain: ChainArgs {
                rpc_url: None,
                rpc_cookie: None,
            },
        }));
        let request = || {
            Request::builder()
                .uri("/api/status")
                .header(header::HOST, "127.0.0.1:3000")
        };
        let local = app.clone().oneshot(request().body(Body::empty())?).await?;
        assert_eq!(local.status(), StatusCode::OK);
        assert_eq!(local.headers()["x-robots-tag"], "noindex, nofollow");
        assert_eq!(local.headers()[header::CACHE_CONTROL], "no-store");
        assert!(
            local.headers()["content-security-policy"]
                .to_str()?
                .contains("frame-ancestors 'none'")
        );
        let foreign = app
            .oneshot(
                request()
                    .header("sec-fetch-site", "cross-site")
                    .body(Body::empty())?,
            )
            .await?;
        assert_eq!(foreign.status(), StatusCode::FORBIDDEN);
        Ok(())
    }

    #[tokio::test]
    async fn setup_receive_and_reject_cross_origin() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let wallet = dir.path().join("wallet.sqlite");
        std::fs::File::create(&wallet)?;
        let config = Config {
            network: Network::Regtest,
            wallet,
            bind: "127.0.0.1:3000".parse()?,
            web: dir.path().to_owned(),
            signer_key: None,
            chain: ChainArgs {
                rpc_url: None,
                rpc_cookie: None,
            },
        };
        let app = router(Arc::new(config));
        let request = |path: &str| {
            Request::builder()
                .uri(path)
                .header(header::HOST, "127.0.0.1:3000")
        };
        let response = app
            .clone()
            .oneshot(request("/api/status").body(Body::empty())?)
            .await?;
        let response: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 64_000).await?)?;
        assert_eq!(response["initialized"], false);

        let keys = [
            generate_key(Network::Regtest)?.1,
            generate_key(Network::Regtest)?.1,
            generate_key(Network::Regtest)?.1,
        ];
        let response = app
            .clone()
            .oneshot(
                request("/api/init")
                    .method("POST")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(json!({ "keys": keys }).to_string()))?,
            )
            .await?;
        assert_eq!(response.status(), StatusCode::OK);

        let response = app
            .clone()
            .oneshot(
                request("/api/receive")
                    .method("POST")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::ORIGIN, "http://127.0.0.1:3000")
                    .body(Body::from("{}"))?,
            )
            .await?;
        assert_eq!(response.status(), StatusCode::OK);
        let response: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 64_000).await?)?;
        assert!(
            response["address"]
                .as_str()
                .is_some_and(|address| address.starts_with("bcrt1"))
        );

        let response = app
            .oneshot(
                request("/api/receive")
                    .method("POST")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::ORIGIN, "http://example.invalid")
                    .body(Body::from("{}"))?,
            )
            .await?;
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        Ok(())
    }

    #[tokio::test]
    async fn signer_mode_has_no_chain_routes_and_never_overwrites_a_key() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let key = dir.path().join("signer.key");
        let config = Config {
            network: Network::Regtest,
            wallet: dir.path().join("signer.sqlite"),
            bind: "127.0.0.1:3001".parse()?,
            web: dir.path().to_owned(),
            signer_key: Some(key.clone()),
            chain: ChainArgs {
                rpc_url: None,
                rpc_cookie: None,
            },
        };
        let app = router(Arc::new(config));
        let send = |route: &str| {
            Request::builder()
                .uri(route)
                .method("POST")
                .header(header::HOST, "127.0.0.1:3001")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from("{}"))
        };
        assert_eq!(
            app.clone().oneshot(send("/api/sync")?).await?.status(),
            StatusCode::NOT_FOUND
        );
        let response = app.clone().oneshot(send("/api/keygen")?).await?;
        let response: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 64_000).await?)?;
        let public = response["public_key"]
            .as_str()
            .context("missing public key")?;
        assert!(public.starts_with("tpub"));
        let original = std::fs::read(&key)?;
        assert_eq!(
            app.oneshot(send("/api/keygen")?).await?.status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
        assert_eq!(std::fs::read(key)?, original);
        Ok(())
    }
}
