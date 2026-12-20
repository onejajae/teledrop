use crate::{
    HttpResult,
    storage::DropFile,
    views::{encode, preview},
};
use axum::{
    extract::Request,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use std::{io::ErrorKind, path::PathBuf, time::SystemTime};
use tower_http::services::ServeFile;

fn http_date(headers: &HeaderMap, name: header::HeaderName) -> Option<SystemTime> {
    httpdate::parse_http_date(headers.get(name)?.to_str().ok()?).ok()
}

// Ignore malformed and multipart ranges. ServeFile handles seeking, streaming,
// HEAD and 416 for a single normalized range.
fn single_range(value: &str, length: u64) -> Option<HeaderValue> {
    let (unit, range) = value.split_once('=')?;
    if !unit.trim().eq_ignore_ascii_case("bytes") {
        return None;
    }
    let (start, end) = range.trim().split_once('-')?;
    let number = |s: &str| {
        let digits = s.trim();
        if !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        digits.parse::<i64>().ok().map(|n| n as u64)
    };
    let range = if start.is_empty() {
        let suffix = number(end)?;
        format!("bytes={}-", length.saturating_sub(suffix))
    } else {
        let first = number(start)?;
        if end.is_empty() {
            format!("bytes={first}-")
        } else {
            let last = number(end)?;
            if first > last {
                return None;
            }
            format!("bytes={first}-{last}")
        }
    };
    range.parse().ok()
}

async fn prepare_request(path: &std::path::Path, headers: &mut HeaderMap) {
    let now = SystemTime::now();
    for name in [header::IF_MODIFIED_SINCE, header::IF_UNMODIFIED_SINCE] {
        if http_date(headers, name.clone()).is_some_and(|date| date > now) {
            headers.remove(name);
        }
    }
    if headers.get_all(header::RANGE).iter().nth(1).is_some() {
        headers.remove(header::RANGE);
        return;
    }
    let Some(range) = headers.remove(header::RANGE) else {
        return;
    };
    // Use the physical file's length and last write time, including imported files.
    let Ok(meta) = tokio::fs::metadata(path).await else {
        return;
    };
    if let Some(date) = http_date(headers, header::IF_RANGE)
        && let Ok(modified) = meta.modified()
        && modified
            .duration_since(date)
            .is_ok_and(|elapsed| elapsed.as_secs() > 0)
    {
        return;
    }
    if let Ok(raw) = range.to_str()
        && let Some(normalized) = single_range(raw, meta.len())
    {
        headers.insert(header::RANGE, normalized);
    }
}

pub async fn serve(
    path: PathBuf,
    mut request: Request,
    d: &DropFile,
    inline: bool,
) -> HttpResult<Response> {
    prepare_request(&path, request.headers_mut()).await;
    let mut r = match ServeFile::new(path).try_call(request).await {
        Ok(response) => response.into_response(),
        Err(e) => match e.kind() {
            ErrorKind::NotFound | ErrorKind::NotADirectory | ErrorKind::PermissionDenied => {
                return Err(StatusCode::NOT_FOUND.into());
            }
            _ => return Err(anyhow::Error::from(e).into()),
        },
    };
    // ServeFile represents an empty file as "bytes 0-0/0". No byte exists at offset zero.
    if r.status() == StatusCode::PARTIAL_CONTENT
        && r.headers()
            .get(header::CONTENT_LENGTH)
            .is_some_and(|v| v == "0")
    {
        *r.status_mut() = StatusCode::RANGE_NOT_SATISFIABLE;
        r.headers_mut()
            .insert(header::CONTENT_RANGE, HeaderValue::from_static("bytes */0"));
    }
    if r.status().is_success() {
        let mode = if inline && preview(&d.mime) != "None" {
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
            HeaderValue::from_str(d.mime.trim())
                .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream")),
        );
    }
    Ok(r)
}
