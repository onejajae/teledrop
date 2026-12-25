use crate::{
    App, Fields, HttpResult, Posted,
    security::{self, Client},
    views::encode,
};
use axum::{
    extract::{Extension, Query, State},
    http::{HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use serde_json::json;
use zeroize::Zeroizing;
pub fn redirect(url: &str) -> Response {
    match HeaderValue::from_str(url) {
        Ok(location) => (
            StatusCode::FOUND,
            [(axum::http::header::LOCATION, location)],
        )
            .into_response(),
        Err(_) => StatusCode::BAD_REQUEST.into_response(),
    }
}
pub fn navigate(ctx: &Client, url: &str) -> Response {
    if ctx.hx {
        (StatusCode::NO_CONTENT, [("hx-redirect", url)]).into_response()
    } else {
        redirect(url)
    }
}
pub fn challenge(ctx: &Client) -> Response {
    if ctx.hx {
        ([("hx-redirect", "/login")], "").into_response()
    } else {
        redirect(&format!("/login?ReturnUrl={}", encode(&ctx.uri)))
    }
}
fn local_url(value: Option<&String>) -> &str {
    value
        .map(String::as_str)
        .filter(|s| {
            s.starts_with('/')
                && !s.starts_with("//")
                && !s.contains('\\')
                && !s.chars().any(char::is_control)
        })
        .unwrap_or("/")
}
pub fn csrf(expected: &str, form: &Fields) -> HttpResult<()> {
    if !form
        .get("__RequestVerificationToken")
        .is_some_and(|v| security::equal(expected, v))
    {
        return Err(StatusCode::BAD_REQUEST.into());
    }
    Ok(())
}
pub async fn login(
    State(app): State<App>,
    Extension(ctx): Extension<Client>,
    Query(q): Query<Fields>,
) -> HttpResult<Response> {
    let url = local_url(q.get("ReturnUrl"));
    if ctx.owner() {
        return Ok(redirect(url));
    }
    app.render(&ctx, "login", json!({"return_url":url}), &q)
        .await
}
pub async fn sign_in(
    State(app): State<App>,
    Extension(ctx): Extension<Client>,
    Query(q): Query<Fields>,
    Posted(mut f): Posted,
) -> HttpResult<Response> {
    csrf(&ctx.browser_csrf, &f)?;
    let return_url = f.remove("ReturnUrl");
    let url = local_url(return_url.as_ref().or(q.get("ReturnUrl")));
    if ctx.owner() {
        return Ok(redirect(url));
    }
    let username = f.remove("Username").unwrap_or_default();
    let password = Zeroizing::new(f.remove("Password").unwrap_or_default());
    let error = if username.trim().is_empty() || password.trim().is_empty() {
        "Login.Required"
    } else {
        let hash = app.owner_password_hash.clone();
        let valid = app
            .password_work(move || security::verify(&hash, &password))
            .await?;
        if valid && username == app.owner_username {
            let mut r = redirect(url);
            app.sign_in(&mut r, &ctx).await?;
            return Ok(r);
        }
        "Login.Invalid"
    };
    app.render(
        &ctx,
        "login",
        json!({"error_key":error,"username":username,"return_url":url}),
        &q,
    )
    .await
}
pub async fn home(
    State(app): State<App>,
    Extension(ctx): Extension<Client>,
    Query(q): Query<Fields>,
) -> HttpResult<Response> {
    if !ctx.owner() {
        return Ok(challenge(&ctx));
    }
    let part = if q
        .get("handler")
        .is_some_and(|s| s.eq_ignore_ascii_case("DropList"))
    {
        "list"
    } else {
        "home"
    };
    app.render(
        &ctx,
        part,
        json!({"deleted":q.get("deleted").is_some_and(|s|s.eq_ignore_ascii_case("true"))}),
        &q,
    )
    .await
}
pub async fn logout(
    State(app): State<App>,
    Extension(ctx): Extension<Client>,
    Query(q): Query<Fields>,
    Posted(f): Posted,
) -> HttpResult<Response> {
    if !ctx.owner() {
        return Ok(challenge(&ctx));
    }
    csrf(&ctx.csrf, &f)?;
    if !q
        .get("handler")
        .is_some_and(|s| s.eq_ignore_ascii_case("Logout"))
    {
        return Err(StatusCode::NOT_FOUND.into());
    }
    app.sign_out(&ctx).await?;
    let mut r = redirect("/login");
    security::add_cookie(&mut r, &ctx, security::SESSION, "", Some(0));
    Ok(r)
}
pub async fn language(
    Extension(ctx): Extension<Client>,
    headers: HeaderMap,
    Posted(f): Posted,
) -> HttpResult<Response> {
    csrf(&ctx.browser_csrf, &f)?;
    let lang = f.get("language").map(String::as_str).unwrap_or("");
    if !matches!(lang, "ko" | "en") {
        return Err(StatusCode::BAD_REQUEST.into());
    }
    let mut r = if security::header(&headers, "x-requested-with") == "XMLHttpRequest" {
        StatusCode::NO_CONTENT.into_response()
    } else {
        redirect(local_url(f.get("returnUrl")))
    };
    security::add_cookie(&mut r, &ctx, security::LANGUAGE, lang, Some(365 * 86400));
    Ok(r)
}
pub async fn upload_page(Extension(ctx): Extension<Client>) -> Response {
    if ctx.owner() {
        redirect("/")
    } else {
        challenge(&ctx)
    }
}
pub async fn error(
    State(app): State<App>,
    Extension(ctx): Extension<Client>,
) -> HttpResult<Response> {
    app.render(
        &ctx,
        "error",
        json!({"request_id":ctx.request_id}),
        &Fields::default(),
    )
    .await
}
