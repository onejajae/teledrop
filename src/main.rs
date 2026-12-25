mod assets;
mod config;
mod download;
mod drops;
mod icons;
mod pages;
mod routing;
mod security;
mod storage;
mod upload;
mod views;
mod words;

use anyhow::{Context, Result, ensure};
use axum::{
    Router,
    extract::DefaultBodyLimit,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, env, net::SocketAddr, path::PathBuf, sync::Arc};
use tokio::sync::Semaphore;

// Query and ordinary form field names are case-insensitive. Uploads have their own rules.
#[derive(Default, serde::Deserialize)]
#[serde(from = "Vec<(String, String)>")]
pub struct Fields(HashMap<String, String>);

impl From<Vec<(String, String)>> for Fields {
    fn from(pairs: Vec<(String, String)>) -> Self {
        let mut fields = Self::default();
        for (name, value) in pairs {
            fields.insert(name, value);
        }
        fields
    }
}

impl Fields {
    fn insert(&mut self, mut name: String, value: String) {
        name.make_ascii_lowercase();
        self.0.entry(name).or_insert(value);
    }
    fn get(&self, key: &str) -> Option<&String> {
        self.0.get(&key.to_ascii_lowercase())
    }
    fn remove(&mut self, key: &str) -> Option<String> {
        self.0.remove(&key.to_ascii_lowercase())
    }
}
pub type HttpResult<T> = Result<T, HttpError>;
pub enum HttpError {
    Status(StatusCode),
    Internal(anyhow::Error),
}
impl From<anyhow::Error> for HttpError {
    fn from(e: anyhow::Error) -> Self {
        Self::Internal(e)
    }
}
impl From<StatusCode> for HttpError {
    fn from(s: StatusCode) -> Self {
        Self::Status(s)
    }
}
impl IntoResponse for HttpError {
    fn into_response(self) -> Response {
        match self {
            Self::Status(code) => code.into_response(),
            Self::Internal(e) => {
                let mut response = StatusCode::INTERNAL_SERVER_ERROR.into_response();
                response.extensions_mut().insert(Arc::new(e));
                response
            }
        }
    }
}

#[derive(Clone)]
pub struct App(Arc<Config>);
impl std::ops::Deref for App {
    type Target = Config;
    fn deref(&self) -> &Config {
        &self.0
    }
}
pub struct Config {
    store: storage::Store,
    key: Vec<u8>,
    views: minijinja::Environment<'static>,
    directory: PathBuf,
    owner_username: String,
    owner_password_hash: String,
    owner_binding: String,
    api_key: String,
    upload_limit: Option<usize>,
    forwarded: bool,
    hash_slots: Arc<Semaphore>,
}

impl App {
    async fn password_work<T: Send + 'static>(
        &self,
        job: impl FnOnce() -> T + Send + 'static,
    ) -> HttpResult<T> {
        let slot = self
            .hash_slots
            .clone()
            .acquire_owned()
            .await
            .map_err(anyhow::Error::from)?;
        Ok(tokio::task::spawn_blocking(move || {
            let _slot = slot;
            job()
        })
        .await
        .map_err(anyhow::Error::from)?)
    }
}
#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    if args.first().is_some_and(|s| s == "hash-password") {
        std::process::exit(security::hash_command(&args[1..])?);
    }
    let addresses = config::listen_addresses(&args)?;
    let owner_username = env::var("WEB_USERNAME").context("WEB_USERNAME must be set")?;
    ensure!(
        !owner_username.trim().is_empty(),
        "WEB_USERNAME must be set"
    );
    let owner_password_hash =
        env::var("WEB_PASSWORD").context("WEB_PASSWORD must be an Argon2id hash")?;
    ensure!(
        argon2::PasswordHash::new(&owner_password_hash)
            .is_ok_and(|p| p.algorithm.as_str() == "argon2id"
                && p.hash.is_some()
                && p.salt.is_some()),
        "WEB_PASSWORD must be an Argon2id hash"
    );
    let upload_limit = config::upload_limit()?;
    let (database, flags) = config::database()?;
    let directory = PathBuf::from(env::var_os("SHARE_DIRECTORY").unwrap_or_else(|| "share".into()));
    std::fs::create_dir_all(&directory)?;
    let assets =
        PathBuf::from(env::var_os("TELEDROP_ASSETS").unwrap_or_else(|| "ui/wwwroot".into()));
    let aliases = assets::fingerprinted(&assets)?;
    let views = views::environment(aliases.clone())?;
    let (store, key) = storage::Store::open(database, flags).await?;
    let app = App(Arc::new(Config {
        store,
        key,
        views,
        directory,
        owner_binding: hex::encode(Sha256::digest(owner_password_hash.as_bytes())),
        owner_username,
        owner_password_hash,
        api_key: env::var("TELEDROP_API_KEY").unwrap_or_default(),
        upload_limit,
        hash_slots: Arc::new(Semaphore::new(2)),
        forwarded: config::forwarded_headers_enabled(),
    }));
    let uploads = Router::new()
        .route("/api/upload", post(upload::api))
        .route(
            "/upload",
            get(pages::upload_page)
                .head(upload::check)
                .post(upload::web),
        )
        .layer(upload_limit.map_or_else(DefaultBodyLimit::disable, DefaultBodyLimit::max));
    let dynamic = Router::new()
        .route("/", get(pages::home).post(pages::logout))
        .route("/login", get(pages::login).post(pages::sign_in))
        .route("/settings/language", post(pages::language))
        .route("/Error", get(pages::error).post(pages::error))
        .route("/drops/{slug}", get(drops::detail).post(drops::change))
        .route("/d/{slug}", get(drops::download))
        .route("/{slug}", get(drops::public).post(drops::unlock))
        .layer(DefaultBodyLimit::max(4 * 1024 * 1024))
        .merge(uploads)
        .fallback(|| async { StatusCode::NOT_FOUND })
        .layer(axum::middleware::from_fn_with_state(
            app.clone(),
            security::middleware,
        ))
        .with_state(app);
    // Path matching happens before a route's own middleware, so normalize on the outer service.
    let router = Router::new()
        .fallback_service(dynamic.merge(assets::router(&assets, &aliases)))
        .layer(axum::middleware::map_request(routing::normalize));
    let mut servers = tokio::task::JoinSet::new();
    for addr in addresses {
        let listener = tokio::net::TcpListener::bind(&addr).await?;
        eprintln!("Listening on {}", listener.local_addr()?);
        let service = router
            .clone()
            .into_make_service_with_connect_info::<SocketAddr>();
        servers.spawn(async move {
            axum::serve(listener, service)
                .with_graceful_shutdown(shutdown())
                .await
        });
    }
    while let Some(result) = servers.join_next().await {
        result??;
    }
    Ok(())
}
async fn shutdown() {
    #[cfg(unix)]
    {
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                .expect("SIGTERM handler");
        tokio::select! {_ = tokio::signal::ctrl_c()=>(), _ = terminate.recv()=>()}
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

pub struct Posted(Fields);
impl axum::extract::FromRequest<App> for Posted {
    type Rejection = HttpError;
    async fn from_request(
        request: axum::extract::Request,
        state: &App,
    ) -> Result<Self, Self::Rejection> {
        use axum::extract::{Form, Multipart};
        if security::header(request.headers(), "content-type").starts_with("multipart/form-data") {
            let mut multipart = Multipart::from_request(request, state)
                .await
                .map_err(|_| StatusCode::BAD_REQUEST)?;
            let mut fields = Fields::default();
            while let Some(field) = multipart.next_field().await.map_err(|e| e.status())? {
                let key = field.name().ok_or(StatusCode::BAD_REQUEST)?.to_owned();
                if field.file_name().is_some() {
                    return Err(StatusCode::BAD_REQUEST.into());
                }
                fields.insert(key, field.text().await.map_err(|e| e.status())?);
            }
            Ok(Posted(fields))
        } else {
            let Form(fields) = Form::<Fields>::from_request(request, state)
                .await
                .map_err(|e| e.status())?;
            Ok(Posted(fields))
        }
    }
}
