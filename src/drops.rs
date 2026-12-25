use crate::{
    App, Fields, HttpResult, Posted,
    pages::{challenge, csrf, navigate, redirect},
    security::{self, Client},
    storage::{DropAccess, DropFile, MAX_DESCRIPTION_UNITS, blob_path, fits_utf16, normalize_slug},
    views::encode,
};
use axum::{
    extract::{DefaultBodyLimit, Extension, FromRequest, Path, Query, Request, State},
    http::{HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use uuid::Uuid;
use zeroize::Zeroizing;

async fn fragment(
    app: &App,
    ctx: &Client,
    part: &str,
    outcome: &str,
    mut extra: Value,
) -> HttpResult<Response> {
    extra["part"] = json!(part);
    let mut r = app.render(ctx, "change", extra, &Fields::default()).await?;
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
    if !ctx.owner() {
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
            .recovery_state(id.to_string().to_uppercase())
            .await?
        {
            let mut r = fragment(&app, &ctx, "recovery", "read", json!({"drop":drop})).await?;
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
                ("x-drop-location", "/?deleted=True"),
            ],
        )
            .into_response());
    }
    let drop = app.store.lookup(slug).await?.ok_or(StatusCode::NOT_FOUND)?;
    if q.get("id")
        .is_some_and(|id| !drop.id.eq_ignore_ascii_case(id))
    {
        return Err(StatusCode::CONFLICT.into());
    }
    if !handler.is_empty() && ctx.hx {
        return Err(StatusCode::NOT_FOUND.into());
    }
    app.render(&ctx, "detail", json!({"drop":drop}), &q).await
}

enum Change {
    Favorite(bool),
    Metadata(Option<String>),
    Access(DropAccess),
    Rename(String),
    Delete,
}
enum Outcome {
    Changed(Change),
    Missing,
    Taken,
}
impl App {
    async fn update(&self, id: String, slug: String, change: Change) -> anyhow::Result<Outcome> {
        let directory = self.directory.clone();
        self.store.run(move |db| {
            // Match both identity and URL if another request renames this Drop.
            let count = match &change {
                Change::Favorite(value) => db.execute(
                    "UPDATE Drops SET IsFavorite=?1 WHERE Id=?2 AND Slug=?3",
                    params![value, id, slug],
                )?,
                Change::Metadata(text) => db.execute(
                    "UPDATE Drops SET Description=?1 WHERE Id=?2 AND Slug=?3",
                    params![text, id, slug],
                )?,
                Change::Access(access) => {
                    let (private, drop_password_hash) = access.columns();
                    db.execute(
                        "UPDATE Drops SET IsPrivate=?1, DropPasswordHash=?2 WHERE Id=?3 AND Slug=?4",
                        params![private, drop_password_hash, id, slug],
                    )?
                }
                Change::Rename(new) => match db.execute(
                    "UPDATE Drops SET Slug=?1 WHERE Id=?2 AND Slug=?3",
                    params![new, id, slug],
                ) {
                    Err(rusqlite::Error::SqliteFailure(error, _))
                        if error.extended_code.get() == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE => return Ok(Outcome::Taken),
                    other => other?,
                },
                Change::Delete => {
                    // RETURNING can yield a row before SQLite has committed the deletion.
                    let tx = db.transaction()?;
                    let location: Option<String> = tx.query_row(
                        "DELETE FROM Drops WHERE Id=?1 AND Slug=?2 RETURNING Location",
                        params![id, slug],
                        |row| row.get(0),
                    ).optional()?;
                    let Some(location) = location else { return Ok(Outcome::Missing); };
                    tx.commit()?;
                    if let Some(path) = blob_path(&directory, &location)
                        && let Err(error) = std::fs::remove_file(path)
                        && error.kind() != std::io::ErrorKind::NotFound {
                        eprintln!("blob cleanup failed: {error}");
                    }
                    1
                }
            };
            Ok(if count == 0 { Outcome::Missing } else { Outcome::Changed(change) })
        }).await
    }
}

pub async fn change(
    State(app): State<App>,
    Extension(ctx): Extension<Client>,
    Path(slug): Path<String>,
    Query(q): Query<Fields>,
    mut request: Request,
) -> HttpResult<Response> {
    if !ctx.owner() {
        return Ok(challenge(&ctx));
    }
    let part = q
        .get("handler")
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if part == "metadata" {
        // One UTF-16 unit takes at most three UTF-8 bytes, each encoded as %XX.
        // Leave room for field names, the Drop ID and the CSRF token.
        DefaultBodyLimit::max(9 * MAX_DESCRIPTION_UNITS + 4096).apply(&mut request);
    }
    let Posted(mut f) = Posted::from_request(request, &app).await?;
    csrf(&ctx.csrf, &f)?;
    let id = f
        .remove("DropId")
        .filter(|id| !id.is_empty())
        .ok_or(StatusCode::BAD_REQUEST)?
        .to_ascii_uppercase();
    let action = match part.as_str() {
        "favorite" => {
            let value = f
                .get("IsFavorite")
                .and_then(|s| s.to_ascii_lowercase().parse().ok())
                .ok_or(StatusCode::BAD_REQUEST)?;
            Ok(Change::Favorite(value))
        }
        "metadata" => {
            let text = f.get("DescriptionInput").map_or("", String::as_str);
            if !fits_utf16(text, MAX_DESCRIPTION_UNITS) {
                return Err(StatusCode::BAD_REQUEST.into());
            }
            let text = text.trim();
            Ok(Change::Metadata(
                (!text.is_empty()).then(|| text.to_owned()),
            ))
        }
        "access" => match f.get("Access").map(|s| s.to_ascii_lowercase()).as_deref() {
            Some("private" | "0") => Ok(Change::Access(DropAccess::Private)),
            Some("public" | "1") => Ok(Change::Access(DropAccess::Public)),
            Some("password" | "2") => {
                let pw = Zeroizing::new(f.remove("NewDropPassword").unwrap_or_default());
                let confirmation =
                    Zeroizing::new(f.remove("ConfirmDropPassword").unwrap_or_default());
                if pw.trim().is_empty() || confirmation.trim().is_empty() {
                    Err(("password_error", "Password.Required"))
                } else if pw != confirmation {
                    Err(("password_error", "Password.Mismatch"))
                } else {
                    let drop_password_hash =
                        app.password_work(move || security::hash(&pw)).await??;
                    Ok(Change::Access(DropAccess::Password { drop_password_hash }))
                }
            }
            _ => return Err(StatusCode::BAD_REQUEST.into()),
        },
        "slug" => normalize_slug(f.get("SlugInput").map_or("", String::as_str))
            .map(Change::Rename)
            .map_err(|key| ("slug_error", key)),
        "delete" => Ok(Change::Delete),
        _ => return Err(StatusCode::NOT_FOUND.into()),
    };
    let (field, key) = match action {
        Err(validation) => validation,
        Ok(action) => match app.update(id.clone(), slug.clone(), action).await? {
            Outcome::Missing => {
                // A reused URL is a conflict. A removed URL is still a 404.
                return Err(if app.store.lookup(slug).await?.is_some() {
                    StatusCode::CONFLICT
                } else {
                    StatusCode::NOT_FOUND
                }
                .into());
            }
            Outcome::Taken => ("slug_error", "Url.Taken"),
            Outcome::Changed(change) => {
                // Render only the committed field. Never re-resolve a possibly reused slug.
                let mut extra = json!({"drop": {"id":id, "slug":slug}});
                let drop = &mut extra["drop"];
                match change {
                    Change::Rename(new) => return Ok(navigate(&ctx, &format!("/drops/{new}"))),
                    Change::Delete => return Ok(navigate(&ctx, "/?deleted=True")),
                    _ if !ctx.hx => return Ok(redirect(&format!("/drops/{}", encode(&slug)))),
                    Change::Favorite(value) => drop["favorite"] = json!(value),
                    Change::Metadata(text) => drop["description"] = text.into(),
                    Change::Access(access) => drop["level"] = json!(access),
                }
                return fragment(&app, &ctx, &part, "changed", extra).await;
            }
        },
    };
    let drop = app.store.lookup(slug).await?.ok_or(StatusCode::NOT_FOUND)?;
    if drop.id != id {
        return Err(StatusCode::CONFLICT.into());
    }
    let mut extra = json!({"drop":drop, (field):key});
    if let Some(input) = f.get("SlugInput") {
        extra["slug_input"] = json!(input.trim().to_ascii_lowercase());
    }
    if ctx.hx {
        return fragment(&app, &ctx, &part, "invalid", extra).await;
    }
    app.render(&ctx, "detail", extra, &q).await
}

enum Access {
    Allowed(Box<DropFile>),
    Locked { drop_password_hash: String },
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
    let Some(drop) = app.store.lookup(slug.into()).await? else {
        return Ok(if ctx.owner() {
            Access::Missing
        } else {
            Access::Login
        });
    };
    if ctx.owner() {
        return Ok(Access::Allowed(Box::new(drop)));
    }
    Ok(match drop.access {
        DropAccess::Private => Access::Login,
        DropAccess::Password { drop_password_hash }
            if unlock || !app.unlocked(headers, slug, &drop_password_hash) =>
        {
            Access::Locked { drop_password_hash }
        }
        DropAccess::Public | DropAccess::Password { .. } => Access::Allowed(Box::new(drop)),
    })
}
async fn locked(app: &App, ctx: &Client, slug: &str, invalid: bool) -> HttpResult<Response> {
    let mut r = app
        .render(
            ctx,
            "public",
            json!({"slug":slug,"locked":true,"unlock_error":invalid}),
            &Fields::default(),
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
        Access::Locked { .. } => locked(&app, &ctx, &slug, false).await,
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
    csrf(&ctx.browser_csrf, &f)?;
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
        Access::Locked { drop_password_hash } => {
            let check = drop_password_hash.clone();
            let pw = Zeroizing::new(f.remove("DropPassword").unwrap_or_default());
            if !app
                .password_work(move || security::verify(&check, &pw))
                .await?
            {
                return locked(&app, &ctx, &slug, true).await;
            }
            app.grant(&mut r, &ctx, &slug, &drop_password_hash);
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
        Access::Locked { .. } => return Err(StatusCode::UNAUTHORIZED.into()),
        Access::Login => return Ok(challenge(&ctx)),
        Access::Missing => return Err(StatusCode::NOT_FOUND.into()),
    };
    let path = blob_path(&app.directory, &d.location).ok_or(StatusCode::NOT_FOUND)?;
    let inline = q
        .get("inline")
        .is_some_and(|s| s.eq_ignore_ascii_case("true"));
    crate::download::serve(path, request, &d, inline).await
}
