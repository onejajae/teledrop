use axum::{extract::Request, http::Uri};
use std::borrow::Cow;

// Normalize only the literal route segments. The stored slug and raw query are case-sensitive.
fn canonical_path(path: &str) -> Cow<'_, str> {
    let path = path
        .strip_suffix('/')
        .filter(|p| !p.is_empty())
        .unwrap_or(path);
    if path.eq_ignore_ascii_case("/index") {
        return "/".into();
    }
    for route in [
        "/login",
        "/upload",
        "/api/upload",
        "/settings/language",
        "/Error",
    ] {
        if route.eq_ignore_ascii_case(path) {
            return route.into();
        }
    }
    if let Some((prefix, slug)) = path.rsplit_once('/') {
        for route in ["/d", "/drops"] {
            if prefix != route && prefix.eq_ignore_ascii_case(route) {
                return format!("{route}/{slug}").into();
            }
        }
    }
    path.into()
}

pub async fn normalize(mut request: Request) -> Request {
    let uri = request.uri();
    let path = canonical_path(uri.path());
    if path != uri.path() {
        let mut target = path.into_owned();
        if let Some(query) = uri.query() {
            target.push('?');
            target.push_str(query);
        }
        let mut parts = uri.clone().into_parts();
        parts.path_and_query = Some(target.parse().expect("normalized path and original query"));
        *request.uri_mut() = Uri::from_parts(parts).expect("original request URI");
    }
    request
}
