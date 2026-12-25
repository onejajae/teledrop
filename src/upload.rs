use crate::{
    App, HttpError, HttpResult,
    pages::{challenge, navigate},
    security::{self, Client},
    storage::{MAX_DESCRIPTION_UNITS, Upload, fits_utf16},
    views::encode,
};
use axum::{
    Json,
    extract::{
        Extension, FromRequest, Multipart, Request, State,
        multipart::{Field, MultipartError},
    },
    http::StatusCode,
    response::{IntoResponse, Response},
};
use http_body_util::{BodyExt, Limited};
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

pub async fn api(
    State(app): State<App>,
    Extension(ctx): Extension<Client>,
    request: Request,
) -> HttpResult<Response> {
    let headers = request.headers();
    if app.api_key.trim().is_empty()
        || headers.get_all("x-api-key").iter().count() != 1
        || !security::equal(security::header(headers, "x-api-key"), &app.api_key)
    {
        return Ok((StatusCode::UNAUTHORIZED, [("www-authenticate", "ApiKey")]).into_response());
    }
    receive(app, ctx, request, false).await
}
// A new sign-in can replace the browser's CSRF cookie while the file stays selected.
pub async fn check(Extension(ctx): Extension<Client>) -> impl IntoResponse {
    (StatusCode::NO_CONTENT, [("x-csrf-token", ctx.csrf)])
}

pub async fn web(
    State(app): State<App>,
    Extension(ctx): Extension<Client>,
    request: Request,
) -> HttpResult<Response> {
    if !ctx.owner() {
        return Ok(challenge(&ctx));
    }
    receive(app, ctx, request, true).await
}
fn malformed(e: MultipartError) -> HttpError {
    if e.status() == StatusCode::PAYLOAD_TOO_LARGE {
        StatusCode::PAYLOAD_TOO_LARGE.into()
    } else {
        StatusCode::BAD_REQUEST.into()
    }
}
async fn read_value(mut field: Field<'_>, max_chars: usize) -> HttpResult<String> {
    let mut bytes = Vec::new();
    while let Some(chunk) = field.chunk().await.map_err(malformed)? {
        // A UTF-16 code unit needs at most three UTF-8 bytes. Keep a hard bound
        // while reading before applying the original form character limit.
        if bytes.len() + chunk.len() > 3 * max_chars {
            return Err(StatusCode::BAD_REQUEST.into());
        }
        bytes.extend_from_slice(&chunk);
    }
    let text = String::from_utf8(bytes).map_err(|_| StatusCode::BAD_REQUEST)?;
    if !fits_utf16(&text, max_chars) {
        return Err(StatusCode::BAD_REQUEST.into());
    }
    Ok(text)
}
fn filename(field: &Field<'_>) -> HttpResult<Option<String>> {
    let headers = field.headers();
    let header_bytes: usize = headers
        .iter()
        .map(|(key, value)| key.as_str().len() + value.as_bytes().len() + 4)
        .sum();
    if headers.len() > 16 || header_bytes > 16384 {
        return Err(StatusCode::BAD_REQUEST.into());
    }
    let disposition = headers
        .get("content-disposition")
        .and_then(|value| std::str::from_utf8(value.as_bytes()).ok())
        .ok_or(StatusCode::BAD_REQUEST)?;
    if !disposition
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .eq_ignore_ascii_case("form-data")
    {
        return Err(StatusCode::BAD_REQUEST.into());
    }
    // The media-type parser handles quoted parameters. RFC 5987 filename* takes
    // precedence over the ASCII fallback supplied by some clients.
    if let Ok(params) = format!("application/{disposition}").parse::<mime::Mime>()
        && let Some(extended) = params.get_param("filename*")
        && let Some((encoding, rest)) = extended.as_str().split_once('\'')
        && encoding.eq_ignore_ascii_case("utf-8")
        && let Some((_, value)) = rest.split_once('\'')
    {
        let name = percent_encoding::percent_decode_str(value)
            .decode_utf8()
            .map_err(|_| StatusCode::BAD_REQUEST)?;
        return Ok(Some(name.into_owned()));
    }
    Ok(field.file_name().map(str::to_owned))
}
async fn store_file(app: &App, mut field: Field<'_>, name: String) -> HttpResult<Upload> {
    let mime = field
        .content_type()
        .unwrap_or("application/octet-stream")
        .to_owned();
    let (dest, temp) = tempfile::NamedTempFile::new_in(&app.directory)
        .map_err(anyhow::Error::from)?
        .into_parts();
    let mut dest = tokio::fs::File::from_std(dest);
    let mut digest = Sha256::new();
    let mut size = 0_i64;
    while let Some(chunk) = field.chunk().await.map_err(malformed)? {
        size = size
            .checked_add(chunk.len() as i64)
            .ok_or(StatusCode::PAYLOAD_TOO_LARGE)?;
        if app.upload_limit.is_some_and(|limit| size > limit as i64) {
            return Err(StatusCode::PAYLOAD_TOO_LARGE.into());
        }
        dest.write_all(&chunk).await.map_err(anyhow::Error::from)?;
        digest.update(chunk);
    }
    dest.flush().await.map_err(anyhow::Error::from)?;
    dest.sync_data().await.map_err(anyhow::Error::from)?;
    Ok(Upload {
        temp,
        name,
        mime,
        hash: hex::encode(digest.finalize()),
        size,
    })
}
pub fn discard_in_flight(request: Request) {
    // Dropping the body closes HTTP/1 while the client is still writing, so it
    // can see a broken pipe instead of the error response. Discard only in-flight data,
    // without delaying the response or soliciting a 100-continue upload.
    if !request.headers().contains_key(axum::http::header::EXPECT) {
        let mut body = Limited::new(request.into_body(), 2 * 1024 * 1024);
        tokio::spawn(async move {
            let drain = async { while let Some(Ok(_)) = body.frame().await {} };
            let _ = tokio::time::timeout(std::time::Duration::from_secs(2), drain).await;
        });
    }
}

async fn receive(app: App, ctx: Client, request: Request, web: bool) -> HttpResult<Response> {
    if let Some(limit) = app.upload_limit
        && request
            .headers()
            .get("content-length")
            .and_then(|x| x.to_str().ok()?.parse::<u64>().ok())
            .is_some_and(|n| n > limit as u64)
    {
        discard_in_flight(request);
        return Err(StatusCode::PAYLOAD_TOO_LARGE.into());
    }
    let content = security::header(request.headers(), "content-type")
        .parse::<mime::Mime>()
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    if content.essence_str() != "multipart/form-data"
        || !content
            .get_param("boundary")
            .is_some_and(|b| !b.as_str().is_empty() && b.as_str().len() <= 128)
    {
        return Err(StatusCode::BAD_REQUEST.into());
    }
    let mut multipart = Multipart::from_request(request, &app)
        .await
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    let mut upload = None;
    let mut description = None;
    let mut csrf_ok = false;
    let mut values = 0;
    while let Some(field) = multipart.next_field().await.map_err(malformed)? {
        let name = field.name().unwrap_or("").to_owned();
        if let Some(original) = filename(&field)? {
            if upload.is_some()
                || (web && (!csrf_ok || name != "File"))
                || (!web && !name.eq_ignore_ascii_case("file"))
            {
                return Err(StatusCode::BAD_REQUEST.into());
            }
            let file_name = original.rsplit(['/', '\\']).next().unwrap_or("").to_owned();
            if file_name.trim().is_empty() {
                return Err(StatusCode::BAD_REQUEST.into());
            }
            upload = Some(store_file(&app, field, file_name).await?);
        } else {
            values += 1;
            if values > 1024 {
                return Err(StatusCode::BAD_REQUEST.into());
            }
            if web {
                if name != "__RequestVerificationToken"
                    || csrf_ok
                    || !security::equal(&ctx.csrf, &read_value(field, 4096).await?)
                {
                    return Err(StatusCode::BAD_REQUEST.into());
                }
                csrf_ok = true;
            } else if name.eq_ignore_ascii_case("description") {
                let text = read_value(field, MAX_DESCRIPTION_UNITS).await?;
                description = (!text.is_empty()).then_some(text);
            } else {
                return Err(StatusCode::BAD_REQUEST.into());
            }
        }
    }
    let drop = app
        .store
        .insert(upload.ok_or(StatusCode::BAD_REQUEST)?, description)
        .await?;
    if web {
        Ok(navigate(&ctx, &format!("/drops/{}", encode(&drop.slug))))
    } else {
        Ok(Json(json!({
            "slug": drop.slug,
            "url": format!("/{}", encode(&drop.slug)),
            "fileName": drop.name,
            "sizeBytes": drop.size
        }))
        .into_response())
    }
}
