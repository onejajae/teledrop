mod assets;
mod drops;
mod icons;
mod pages;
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
use std::{collections::HashMap, env, path::PathBuf, sync::Arc};
use tokio::sync::Semaphore;

pub type Fields = HashMap<String, String>;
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
                eprintln!("request failed: {e:#}");
                StatusCode::INTERNAL_SERVER_ERROR.into_response()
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
    user: String,
    password: String,
    owner_binding: String,
    api_key: String,
    max: usize,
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
fn database_path(directory: &std::path::Path) -> Result<PathBuf> {
    if let Some(path) = env::var_os("TELEDROP_DATABASE") {
        return Ok(path.into());
    }
    if let Ok(cs) = env::var("ConnectionStrings__DefaultConnection") {
        for part in cs.split(';') {
            if let Some((key, path)) = part.split_once('=')
                && matches!(
                    key.trim().to_ascii_lowercase().as_str(),
                    "data source" | "datasource" | "filename"
                )
            {
                return Ok(path.trim().into());
            }
        }
        anyhow::bail!("ConnectionStrings__DefaultConnection requires Data Source");
    }
    Ok(directory.join("database.db"))
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    if args.first().is_some_and(|s| s == "hash-password") {
        std::process::exit(security::hash_command(&args[1..])?);
    }
    ensure!(args.is_empty(), "Usage: teledrop [hash-password [--stdin]]");
    let user = env::var("WEB_USERNAME").context("WEB_USERNAME must be set")?;
    ensure!(!user.trim().is_empty(), "WEB_USERNAME must be set");
    let password = env::var("WEB_PASSWORD").context("WEB_PASSWORD must be an Argon2id hash")?;
    ensure!(
        argon2::PasswordHash::new(&password).is_ok_and(|p| p.algorithm.as_str() == "argon2id"
            && p.hash.is_some()
            && p.salt.is_some()),
        "WEB_PASSWORD must be an Argon2id hash"
    );
    let max = env::var("MAX_UPLOAD_BYTES")
        .unwrap_or_else(|_| "1073741824".into())
        .parse::<usize>()
        .context("MAX_UPLOAD_BYTES must be a positive byte count")?;
    ensure!(
        max > 0 && max <= i64::MAX as usize,
        "MAX_UPLOAD_BYTES out of range"
    );
    let directory = PathBuf::from(env::var_os("SHARE_DIRECTORY").unwrap_or_else(|| "share".into()));
    std::fs::create_dir_all(&directory)?;
    let assets =
        PathBuf::from(env::var_os("TELEDROP_ASSETS").unwrap_or_else(|| "ui/wwwroot".into()));
    let aliases = assets::fingerprinted(&assets)?;
    let views = views::environment(aliases.clone())?;
    let (store, key) = storage::Store::open(database_path(&directory)?).await?;
    let app = App(Arc::new(Config {
        store,
        key,
        views,
        directory,
        owner_binding: hex::encode(Sha256::digest(password.as_bytes())),
        user,
        password,
        api_key: env::var("TELEDROP_API_KEY").unwrap_or_default(),
        max,
        hash_slots: Arc::new(Semaphore::new(2)),
        forwarded: env::var("ASPNETCORE_FORWARDEDHEADERS_ENABLED")
            .is_ok_and(|s| s.eq_ignore_ascii_case("true")),
    }));
    let uploads = Router::new()
        .route("/api/upload", post(upload::api))
        .route("/upload", get(pages::upload_page).post(upload::web))
        .layer(DefaultBodyLimit::max(max));
    let dynamic = Router::new()
        .route("/", get(pages::home).post(pages::logout))
        .route("/login", get(pages::login).post(pages::sign_in))
        .route(
            "/settings/language",
            get(|| async { StatusCode::NOT_FOUND }).post(pages::language),
        )
        .route("/Error", get(pages::error).post(pages::error))
        .route("/drops/{slug}", get(drops::detail).post(drops::change))
        .route("/d/{slug}", get(drops::download))
        .route("/{slug}", get(drops::public).post(drops::unlock))
        .layer(DefaultBodyLimit::max(max.min(4 * 1024 * 1024)))
        .merge(uploads)
        .layer(axum::middleware::from_fn_with_state(
            app.clone(),
            security::middleware,
        ))
        .with_state(app);
    let router = dynamic.merge(assets::router(&assets, &aliases));
    let addr = env::var("TELEDROP_LISTEN").unwrap_or_else(|_| "0.0.0.0:8080".into());
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    eprintln!("Listening on {}", listener.local_addr()?);
    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown())
        .await?;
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
            let mut fields = Fields::new();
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
