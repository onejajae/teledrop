use crate::{
    App, Fields, HttpResult, Posted,
    pages::{challenge, csrf, navigate, redirect},
    security::{self, Client},
    storage::{DropFile, blob_path, normalize_slug},
    views::{encode, preview},
};
use axum::{
    extract::{Extension, Path, Query, Request, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use tower_http::services::ServeFile;
use uuid::Uuid;
use zeroize::Zeroizing;

async fn fragment(
    app: &App,
    ctx: &Client,
    drop: &DropFile,
    part: &str,
    outcome: &str,
    mut extra: Value,
) -> HttpResult<Response> {
    extra["drop"] = json!(drop);
    extra["part"] = json!(part);
    let mut r = app.render(ctx, "change", extra, &Fields::new()).await?;
    r.headers_mut()
        .insert("x-drop-outcome", HeaderValue::from_str(outcome).unwrap());
    Ok(r)
}

pub async fn detail(
    State(app): State<App>,
    Extension(ctx): Extension<Client>,
    Path(slug): Path<String>,
    Query(q): Query<Fields>,
) -> HttpResult<Response> {
    if !ctx.owner {
        return Ok(challenge(&ctx));
    }
    let handler = q.get("handler").map(String::as_str).unwrap_or("");
    if handler.eq_ignore_ascii_case("RecoveryState") {
        let id = q
            .get("id")
            .and_then(|id| Uuid::parse_str(id).ok())
            .filter(|id| !id.is_nil())
            .ok_or(StatusCode::BAD_REQUEST)?;
        if let Some(drop) = app
            .store
            .lookup(id.to_string().to_uppercase(), true)
            .await?
        {
            let mut r = fragment(&app, &ctx, &drop, "recovery", "read", json!({})).await?;
            r.headers_mut()
                .insert("x-drop-exists", HeaderValue::from_static("true"));
            r.headers_mut().insert(
                "x-drop-location",
                HeaderValue::from_str(&format!("/drops/{}", encode(&drop.slug))).unwrap(),
            );
            return Ok(r);
        }
        return Ok((
            StatusCode::NO_CONTENT,
            [
                ("x-drop-exists", "false"),
                ("x-drop-location", "/?deleted=true"),
            ],
        )
            .into_response());
    }
    let drop = app
        .store
        .lookup(slug, false)
        .await?
        .ok_or(StatusCode::NOT_FOUND)?;
    match handler.to_ascii_lowercase().as_str() {
        "favoritestate" => fragment(&app, &ctx, &drop, "favorite", "read", json!({})).await,
        "sharedstate" => fragment(&app, &ctx, &drop, "shared", "read", json!({})).await,
        _ => app.render(&ctx, "detail", json!({"drop":drop}), &q).await,
    }
}

enum Change {
    Favorite(bool),
    Metadata(Option<String>),
    Access(bool, Option<String>),
    Rename(String),
    Delete,
}
enum Outcome {
    Changed,
    Missing,
    Taken,
}
impl App {
    async fn update(&self, id: String, slug: String, change: Change) -> anyhow::Result<Outcome> {
        let directory = self.directory.clone();
        self.store.run(move |db| {
            // Match both identity and URL if another request renames this Drop.
            let count = match change {
                Change::Favorite(value) => db.execute(
                    "UPDATE Drops SET IsFavorite=?1 WHERE Id=?2 AND Slug=?3",
                    params![value, id, slug],
                )?,
                Change::Metadata(text) => db.execute(
                    "UPDATE Drops SET Description=?1, UpdatedAt=strftime('%Y-%m-%d %H:%M:%f','now')
                     WHERE Id=?2 AND Slug=?3",
                    params![text, id, slug],
                )?,
                Change::Access(private, hash) => db.execute(
                    "UPDATE Drops SET UpdatedAt=CASE WHEN IsPrivate IS ?1 AND DropPasswordHash IS ?2
                          THEN UpdatedAt ELSE strftime('%Y-%m-%d %H:%M:%f','now') END,
                          IsPrivate=?1, DropPasswordHash=?2 WHERE Id=?3 AND Slug=?4",
                    params![private, hash, id, slug],
                )?,
                Change::Rename(new) => match db.execute(
                    "UPDATE Drops SET Slug=?1, UpdatedAt=CASE WHEN Slug=?1 THEN UpdatedAt
                     ELSE strftime('%Y-%m-%d %H:%M:%f','now') END WHERE Id=?2 AND Slug=?3",
                    params![new, id, slug],
                ) {
                    Err(rusqlite::Error::SqliteFailure(error, _))
                        if error.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE => return Ok(Outcome::Taken),
                    other => other?,
                },
                Change::Delete => {
                    let location: Option<String> = db.query_row(
                        "DELETE FROM Drops WHERE Id=?1 AND Slug=?2 RETURNING Location",
                        params![id, slug],
                        |row| row.get(0),
                    ).optional()?;
                    let Some(location) = location else { return Ok(Outcome::Missing); };
                    if let Some(path) = blob_path(&directory, &location)
                        && let Err(error) = std::fs::remove_file(path)
                        && error.kind() != std::io::ErrorKind::NotFound {
                        eprintln!("blob cleanup failed: {error}");
                    }
                    1
                }
            };
            Ok(if count == 0 { Outcome::Missing } else { Outcome::Changed })
        }).await
    }
}

pub async fn change(
    State(app): State<App>,
    Extension(ctx): Extension<Client>,
    Path(slug): Path<String>,
    Query(q): Query<Fields>,
    Posted(mut f): Posted,
) -> HttpResult<Response> {
    if !ctx.owner {
        return Ok(challenge(&ctx));
    }
    csrf(&ctx, &f)?;
    let part = q
        .get("handler")
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let drop = app
        .store
        .lookup(slug.clone(), false)
        .await?
        .ok_or(StatusCode::NOT_FOUND)?;
    let mut dest = format!("/drops/{}", encode(&slug));
    let mut validation = None;
    let mut extra = json!({});
    let action = match part.as_str() {
        "favorite" => Some(Change::Favorite(
            f.get("IsFavorite")
                .and_then(|s| s.to_ascii_lowercase().parse().ok())
                .ok_or(StatusCode::BAD_REQUEST)?,
        )),
        "metadata" => Some(Change::Metadata(
            f.get("DescriptionInput")
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty()),
        )),
        "access" => match f.get("Access").map(|s| s.to_ascii_lowercase()).as_deref() {
            Some("private" | "0") => Some(Change::Access(true, None)),
            Some("public" | "1") => Some(Change::Access(false, None)),
            Some("password" | "2") => {
                let pw = Zeroizing::new(f.remove("NewDropPassword").unwrap_or_default());
                if pw.is_empty() {
                    validation = Some(("password_error", "Password.Required"));
                    None
                } else {
                    Some(Change::Access(
                        false,
                        Some(app.password_work(move || security::hash(&pw)).await??),
                    ))
                }
            }
            _ => return Err(StatusCode::BAD_REQUEST.into()),
        },
        "slug" => {
            let input = f.get("SlugInput").map_or("", String::as_str);
            extra["slug_input"] = json!(input.trim().to_ascii_lowercase());
            match normalize_slug(input) {
                Ok(new) => {
                    dest = format!("/drops/{new}");
                    Some(Change::Rename(new))
                }
                Err(key) => {
                    validation = Some(("slug_error", key));
                    None
                }
            }
        }
        "delete" => {
            dest = "/?deleted=true".into();
            Some(Change::Delete)
        }
        _ => return Err(StatusCode::NOT_FOUND.into()),
    };
    if let Some(action) = action {
        match app.update(drop.id.clone(), slug.clone(), action).await? {
            Outcome::Missing => return Err(StatusCode::NOT_FOUND.into()),
            Outcome::Taken => validation = Some(("slug_error", "Url.Taken")),
            Outcome::Changed => {}
        }
    }
    if let Some((field, key)) = validation {
        extra[field] = json!(key);
        if ctx.hx {
            return fragment(&app, &ctx, &drop, &part, "invalid", extra).await;
        }
        extra["drop"] = json!(drop);
        return app.render(&ctx, "detail", extra, &q).await;
    }
    if matches!(part.as_str(), "slug" | "delete") || !ctx.hx {
        return Ok(navigate(&ctx, &dest));
    }
    let drop = app
        .store
        .lookup(slug, false)
        .await?
        .ok_or(StatusCode::NOT_FOUND)?;
    fragment(&app, &ctx, &drop, &part, "changed", json!({})).await
}

enum Access {
    Allowed(DropFile),
    Locked(DropFile),
    Login,
    Missing,
}
async fn access(
    app: &App,
    ctx: &Client,
    headers: &HeaderMap,
    slug: &str,
    unlock: bool,
) -> HttpResult<Access> {
    let drop = app.store.lookup(slug.into(), false).await?;
    Ok(match drop {
        None if ctx.owner => Access::Missing,
        None => Access::Login,
        Some(d) if d.private && !ctx.owner => Access::Login,
        Some(d)
            if !ctx.owner
                && d.password
                    .as_ref()
                    .is_some_and(|hash| unlock || !app.unlocked(headers, slug, hash)) =>
        {
            Access::Locked(d)
        }
        Some(d) => Access::Allowed(d),
    })
}
async fn locked(app: &App, ctx: &Client, slug: &str, invalid: bool) -> HttpResult<Response> {
    let mut r = app
        .render(
            ctx,
            "public",
            json!({"slug":slug,"locked":true,"unlock_error":invalid}),
            &Fields::new(),
        )
        .await?;
    *r.status_mut() = StatusCode::UNAUTHORIZED;
    Ok(r)
}
pub async fn public(
    State(app): State<App>,
    Extension(ctx): Extension<Client>,
    headers: HeaderMap,
    Path(slug): Path<String>,
    Query(q): Query<Fields>,
) -> HttpResult<Response> {
    match access(&app, &ctx, &headers, &slug, false).await? {
        Access::Allowed(d) => app.render(&ctx, "public", json!({"drop":d}), &q).await,
        Access::Locked(_) => locked(&app, &ctx, &slug, false).await,
        Access::Login => Ok(challenge(&ctx)),
        Access::Missing => Err(StatusCode::NOT_FOUND.into()),
    }
}
pub async fn unlock(
    State(app): State<App>,
    Extension(ctx): Extension<Client>,
    headers: HeaderMap,
    Path(slug): Path<String>,
    Query(q): Query<Fields>,
    Posted(mut f): Posted,
) -> HttpResult<Response> {
    csrf(&ctx, &f)?;
    if !q
        .get("handler")
        .is_some_and(|s| s.eq_ignore_ascii_case("Unlock"))
    {
        return Err(StatusCode::NOT_FOUND.into());
    }
    let mut r = redirect(&format!("/{}", encode(&slug)));
    match access(&app, &ctx, &headers, &slug, true).await? {
        Access::Allowed(_) => Ok(r),
        Access::Login => Ok(challenge(&ctx)),
        Access::Missing => Err(StatusCode::NOT_FOUND.into()),
        Access::Locked(d) => {
            let hash = d.password.unwrap();
            let check = hash.clone();
            let pw = Zeroizing::new(f.remove("DropPassword").unwrap_or_default());
            if !app
                .password_work(move || security::verify(&check, &pw))
                .await?
            {
                return locked(&app, &ctx, &slug, true).await;
            }
            app.grant(&mut r, &ctx, &slug, &hash);
            Ok(r)
        }
    }
}
pub async fn download(
    State(app): State<App>,
    Extension(ctx): Extension<Client>,
    Path(slug): Path<String>,
    Query(q): Query<Fields>,
    request: Request,
) -> HttpResult<Response> {
    let d = match access(&app, &ctx, request.headers(), &slug, false).await? {
        Access::Allowed(d) => d,
        Access::Locked(_) => return Err(StatusCode::UNAUTHORIZED.into()),
        Access::Login => return Ok(challenge(&ctx)),
        Access::Missing => return Err(StatusCode::NOT_FOUND.into()),
    };
    let path = blob_path(&app.directory, &d.location).ok_or(StatusCode::NOT_FOUND)?;
    let mut r = ServeFile::new(path)
        .try_call(request)
        .await
        .map_err(anyhow::Error::from)?
        .into_response();
    if r.status().is_success() {
        let mode = if q
            .get("inline")
            .is_some_and(|s| s.eq_ignore_ascii_case("true"))
            && preview(&d.mime) != "None"
        {
            "inline"
        } else {
            "attachment"
        };
        let ascii: String = d
            .name
            .chars()
            .map(|c| {
                if !c.is_ascii() || c.is_control() || matches!(c, '"' | '\\') {
                    '_'
                } else {
                    c
                }
            })
            .collect();
        let disposition = format!(
            "{mode}; filename=\"{ascii}\"; filename*=UTF-8''{}",
            encode(&d.name)
        );
        r.headers_mut().insert(
            header::CONTENT_DISPOSITION,
            HeaderValue::from_str(&disposition).map_err(anyhow::Error::from)?,
        );
        r.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_str(&d.mime)
                .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream")),
        );
    }
    Ok(r)
}
