use axum::{
    Router,
    extract::Request,
    http::{HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, path::Path};
use tower_http::services::{ServeDir, ServeFile};

pub fn fingerprinted(root: &Path) -> anyhow::Result<HashMap<String, String>> {
    let mut aliases = HashMap::new();
    for (directory, extension) in [
        ("css", "css"),
        ("js", "js"),
        ("fonts", "woff2"),
        ("fonts", "css"),
    ] {
        let dir = root.join(directory);
        if !dir.is_dir() {
            continue;
        }
        for entry in std::fs::read_dir(dir)? {
            let path = entry?.path();
            if path.extension().is_none_or(|e| e != extension) {
                continue;
            }
            let name = path.file_stem().unwrap().to_string_lossy();
            let hash = hex::encode(Sha256::digest(std::fs::read(&path)?));
            aliases.insert(
                format!("/{directory}/{name}.{extension}"),
                format!("/{directory}/{name}.{}.{extension}", &hash[..20]),
            );
        }
    }
    Ok(aliases)
}
pub fn router(root: &Path, aliases: &HashMap<String, String>) -> Router {
    let mut router =
        Router::new().route_service("/favicon.ico", ServeFile::new(root.join("favicon.ico")));
    for dir in ["css", "js", "fonts", "static"] {
        // Match files only. /fonts itself is also a valid share URL.
        let files = Router::new().route_service("/{*file}", ServeDir::new(root.join(dir)));
        router = router.nest(&format!("/{dir}"), files);
    }
    for (path, alias) in aliases {
        let tag =
            HeaderValue::from_str(&format!("\"{}\"", alias.rsplit('.').nth(1).unwrap())).unwrap();
        let route = axum::routing::get_service(ServeFile::new(root.join(&path[1..]))).layer(
            middleware::from_fn(move |req: Request, next: Next| {
                let tag = tag.clone();
                async move {
                    let matches = req
                        .headers()
                        .get(header::IF_NONE_MATCH)
                        .and_then(|v| v.to_str().ok())
                        .is_some_and(|v| {
                            v.split(',').map(str::trim).any(|s| {
                                s == "*" || s.trim_start_matches("W/") == tag.to_str().unwrap()
                            })
                        });
                    let mut response = if matches {
                        StatusCode::NOT_MODIFIED.into_response()
                    } else {
                        next.run(req).await
                    };
                    response.headers_mut().insert(header::ETAG, tag);
                    response.headers_mut().insert(
                        header::CACHE_CONTROL,
                        HeaderValue::from_static("public, max-age=31536000, immutable"),
                    );
                    response
                }
            }),
        );
        router = router.route(alias, route);
    }
    router.layer(middleware::from_fn(|req: Request, next: Next| async move {
        let mut response: Response = next.run(req).await;
        response.headers_mut().insert(
            "x-content-type-options",
            HeaderValue::from_static("nosniff"),
        );
        response
    }))
}
