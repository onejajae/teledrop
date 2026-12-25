use crate::{App, HttpError};
use argon2::{Algorithm, Argon2, Params, PasswordHash, PasswordHasher, PasswordVerifier, Version};
use axum::{
    extract::{ConnectInfo, OriginalUri, Request, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use chrono::Utc;
use hmac::{Hmac, KeyInit, Mac};
use rand::{TryRng, rngs::SysRng};
use rusqlite::OptionalExtension;
use sha2::{Digest, Sha256};
use std::{
    io::{self, BufRead, IsTerminal},
    net::{IpAddr, SocketAddr},
    sync::Arc,
};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

pub const SESSION: &str = "teledrop.owner";
pub const CSRF: &str = "teledrop.csrf";
pub const LANGUAGE: &str = "teledrop.language";
const OWNER_IDLE_SECONDS: i64 = 15 * 60;
const UNLOCK_SECONDS: i64 = 60 * 60;
pub fn hash(password: &str) -> anyhow::Result<String> {
    let argon = Argon2::new(
        Algorithm::Argon2id,
        Version::V0x13,
        Params::new(65536, 3, 1, None)?,
    );
    Ok(argon.hash_password(password.as_bytes())?.to_string())
}
pub fn verify(encoded: &str, password: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(encoded) else {
        return false;
    };
    parsed.algorithm.as_str() == "argon2id"
        && Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok()
}
fn read_hidden(prompt: &str) -> io::Result<Zeroizing<String>> {
    use crossterm::{
        event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
        terminal,
    };
    struct RestoreTerminal;
    impl Drop for RestoreTerminal {
        fn drop(&mut self) {
            let _ = terminal::disable_raw_mode();
            eprintln!();
        }
    }
    terminal::enable_raw_mode()?;
    let _restore = RestoreTerminal;
    eprint!("{prompt}");
    let mut value = Zeroizing::new(String::new());
    loop {
        let Event::Key(key) = event::read()? else {
            continue;
        };
        if key.kind == KeyEventKind::Release {
            continue;
        }
        match key.code {
            KeyCode::Enter => return Ok(value),
            KeyCode::Esc => return Ok(Zeroizing::new(String::new())),
            KeyCode::Backspace => {
                value.pop();
            }
            KeyCode::Char('c' | 'd') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                return Err(io::ErrorKind::Interrupted.into());
            }
            KeyCode::Char(ch)
                if !key.modifiers.contains(KeyModifiers::CONTROL) && !ch.is_control() =>
            {
                value.push(ch)
            }
            _ => {}
        }
    }
}

pub fn hash_command(args: &[String]) -> anyhow::Result<i32> {
    const USAGE: &str = "Usage: hash-password [--stdin]";
    if args == ["--help"] {
        println!(
            "{USAGE}\nRead one line from stdin, or enter and confirm a password in the terminal."
        );
        return Ok(0);
    }
    let password = if args == ["--stdin"] {
        let mut line = String::new();
        io::stdin().lock().read_line(&mut line)?;
        if line.ends_with('\n') {
            line.pop();
            if line.ends_with('\r') {
                line.pop();
            }
        }
        Zeroizing::new(line)
    } else if args.is_empty() && io::stdin().is_terminal() {
        let first = read_hidden("Password: ")?;
        if first.trim().is_empty() {
            anyhow::bail!("Password must not be empty or whitespace.")
        }
        let confirm = read_hidden("Confirm password: ")?;
        anyhow::ensure!(first == confirm, "Passwords do not match.");
        first
    } else {
        eprintln!("{USAGE}. Use a terminal or --stdin.");
        return Ok(2);
    };
    anyhow::ensure!(
        !password.trim().is_empty(),
        "Password must not be empty or whitespace."
    );
    println!("{}", hash(&password)?);
    Ok(0)
}

pub fn random() -> String {
    let mut bytes = [0; 32];
    SysRng
        .try_fill_bytes(&mut bytes)
        .expect("OS randomness unavailable");
    hex::encode(bytes)
}
pub fn equal(a: &str, b: &str) -> bool {
    Sha256::digest(a.as_bytes())
        .ct_eq(&Sha256::digest(b.as_bytes()))
        .into()
}
fn mac(key: &[u8], values: &[&str]) -> Hmac<Sha256> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC supports arbitrary key lengths");
    for value in values {
        mac.update(&(value.len() as u64).to_be_bytes());
        mac.update(value.as_bytes());
    }
    mac
}
pub fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|v| v.trim().split_once('='))
        .find_map(|(key, val)| (key == name).then_some(val))
}
pub fn header<'a>(headers: &'a HeaderMap, name: &str) -> &'a str {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
}
pub fn add_cookie(
    response: &mut Response,
    ctx: &Client,
    name: &str,
    value: &str,
    age: Option<i64>,
) {
    let mut cookie = format!("{name}={value}; Path=/; HttpOnly; SameSite=Lax");
    if let Some(seconds) = age {
        cookie.push_str(&format!("; Max-Age={seconds}"));
    }
    if ctx.secure {
        cookie.push_str("; Secure");
    }
    if let Ok(value) = HeaderValue::from_str(&cookie) {
        response.headers_mut().append(header::SET_COOKIE, value);
    }
}
fn ticket(key: &[u8], purpose: &str, binding: &str, issued: i64) -> String {
    let date = issued.to_string();
    format!(
        "{date}.{}",
        hex::encode(mac(key, &[purpose, binding, &date]).finalize().into_bytes())
    )
}
fn issued(
    key: &[u8],
    purpose: &str,
    binding: &str,
    value: &str,
    lifetime: i64,
    now: i64,
) -> Option<i64> {
    let (date, sig) = value.split_once('.')?;
    let t = date.parse::<i64>().ok()?;
    let age = now.checked_sub(t)?;
    if !(0..lifetime).contains(&age) {
        return None;
    }
    mac(key, &[purpose, binding, date])
        .verify_slice(&hex::decode(sig).ok()?)
        .ok()?;
    Some(t)
}
impl App {
    fn session_cookie(&self, res: &mut Response, ctx: &Client, id: &str, now: i64) {
        let signed = ticket(
            &self.key,
            SESSION,
            &format!("{}:{id}", self.owner_binding),
            now,
        );
        add_cookie(res, ctx, SESSION, &format!("{signed}.{id}"), None);
    }

    pub async fn sign_in(&self, res: &mut Response, ctx: &Client) -> anyhow::Result<()> {
        let browser = hex::encode(Sha256::digest(ctx.browser_csrf.as_bytes()));
        let id = random();
        let session = id.clone();
        self.store
            .run(move |db| {
                // A new login in this browser supersedes any pending renewal from another tab.
                db.execute(
                    "INSERT INTO OwnerSessions(Id,Browser,PurgeAfter) VALUES(?1,?2,unixepoch()+?3)
                     ON CONFLICT(Browser) DO UPDATE SET Id=excluded.Id, PurgeAfter=excluded.PurgeAfter",
                    rusqlite::params![session, browser, 2 * OWNER_IDLE_SECONDS],
                )?;
                Ok(())
            })
            .await?;
        self.session_cookie(res, ctx, &id, Utc::now().timestamp());
        Ok(())
    }

    async fn authenticate(&self, value: &str, now: i64) -> anyhow::Result<Option<String>> {
        let Some((signed, id)) = value.rsplit_once('.') else {
            return Ok(None);
        };
        let binding = format!("{}:{id}", self.owner_binding);
        if issued(
            &self.key,
            SESSION,
            &binding,
            signed,
            OWNER_IDLE_SECONDS,
            now,
        )
        .is_none()
        {
            return Ok(None);
        }
        let id = id.to_owned();
        self.store
            .run(move |db| {
                let active: bool = db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM OwnerSessions WHERE Id=?)",
                    [&id],
                    |row| row.get(0),
                )?;
                Ok(active.then_some(id))
            })
            .await
    }

    async fn renew(&self, res: &mut Response, ctx: &Client, id: &str) -> anyhow::Result<()> {
        let session = id.to_owned();
        let active = self
            .store
            .run(move |db| {
                // The signed timestamp enforces the idle limit. Extend retention
                // only when needed so ordinary Range reads don't write to SQLite.
                let purge_after: Option<i64> = db
                    .query_row(
                        "SELECT PurgeAfter FROM OwnerSessions WHERE Id=?",
                        [&session],
                        |row| row.get(0),
                    )
                    .optional()?;
                let Some(deadline) = purge_after else {
                    return Ok(false);
                };
                if deadline > Utc::now().timestamp() + OWNER_IDLE_SECONDS {
                    return Ok(true);
                }
                // Never recreate a session deleted during a long upload.
                Ok(db.execute(
                    "UPDATE OwnerSessions SET PurgeAfter=unixepoch()+?1 WHERE Id=?2",
                    rusqlite::params![2 * OWNER_IDLE_SECONDS, session],
                )? == 1)
            })
            .await?;
        if active {
            self.session_cookie(res, ctx, id, Utc::now().timestamp());
        }
        Ok(())
    }

    pub async fn sign_out(&self, ctx: &Client) -> anyhow::Result<()> {
        let id = ctx.session_id.clone();
        self.store
            .run(move |db| {
                db.execute("DELETE FROM OwnerSessions WHERE Id=?", [id])?;
                Ok(())
            })
            .await
    }

    pub fn grant(&self, res: &mut Response, ctx: &Client, slug: &str, hash: &str) {
        let name = format!("teledrop.unlock.{slug}");
        add_cookie(
            res,
            ctx,
            &name,
            &ticket(&self.key, &name, hash, Utc::now().timestamp()),
            Some(UNLOCK_SECONDS),
        );
    }
    pub fn unlocked(&self, headers: &HeaderMap, slug: &str, hash: &str) -> bool {
        let name = format!("teledrop.unlock.{slug}");
        cookie(headers, &name)
            .and_then(|value| {
                issued(
                    &self.key,
                    &name,
                    hash,
                    value,
                    UNLOCK_SECONDS,
                    Utc::now().timestamp(),
                )
            })
            .is_some()
    }
}

#[derive(Clone)]
pub struct Client {
    pub browser_csrf: String,
    session_id: Option<String>,
    pub csrf: String,
    pub lang: String,
    pub nonce: String,
    pub request_id: String,
    pub uri: String,
    pub origin: String,
    pub hx: bool,
    pub secure: bool,
}
impl Client {
    pub fn owner(&self) -> bool {
        self.session_id.is_some()
    }
}
fn language(headers: &HeaderMap) -> String {
    if let Some(lang @ ("ko" | "en")) = cookie(headers, LANGUAGE) {
        return lang.into();
    }
    // Honor existing language preferences until the owner or visitor chooses again.
    if let Some(v) = cookie(headers, ".AspNetCore.Culture") {
        let v = percent_encoding::percent_decode_str(v).decode_utf8_lossy();
        for (lang, encoded) in [("ko", "c=ko|uic=ko"), ("en", "c=en|uic=en")] {
            if v == encoded {
                return lang.into();
            }
        }
    }
    let mut best = (0.0, "en");
    for item in headers
        .get_all(header::ACCEPT_LANGUAGE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|line| line.split(','))
    {
        let (tag, q) = item.trim().split_once(';').unwrap_or((item.trim(), "q=1"));
        let q = q
            .trim()
            .strip_prefix("q=")
            .and_then(|s| s.parse::<f32>().ok())
            .unwrap_or(0.);
        let lang = tag.trim().split('-').next().unwrap_or_default();
        if q <= 1. && q > best.0 {
            if lang.eq_ignore_ascii_case("ko") {
                best = (q, "ko")
            } else if lang.eq_ignore_ascii_case("en") {
                best = (q, "en")
            }
        }
    }
    best.1.into()
}
fn last_forwarded<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let line = headers.get_all(name).iter().next_back()?.to_str().ok()?;
    line.rsplit(',').next().map(str::trim)
}

fn forwarded_ip(headers: &HeaderMap) -> Option<IpAddr> {
    let hop = last_forwarded(headers, "x-forwarded-for")?;
    hop.parse()
        .ok()
        .or_else(|| hop.parse::<SocketAddr>().ok().map(|addr| addr.ip()))
}

fn session_cookie_set(headers: &HeaderMap) -> bool {
    headers.get_all(header::SET_COOKIE).iter().any(|value| {
        value
            .as_bytes()
            .strip_prefix(SESSION.as_bytes())
            .is_some_and(|rest| rest.starts_with(b"="))
    })
}

pub async fn middleware(State(app): State<App>, mut request: Request, next: Next) -> Response {
    let headers = request.headers();
    let requested_at = Utc::now().timestamp();
    // The upload API is authenticated only by its key. It cannot extend a browser session.
    let session = if request.uri().path() == "/api/upload" {
        None
    } else {
        cookie(headers, SESSION)
    };
    let authentication = match session {
        Some(value) => app.authenticate(value, requested_at).await,
        None => Ok(None),
    };
    let (session_id, auth_error) = match authentication {
        Ok(id) => (id, None),
        Err(err) => (None, Some(err)),
    };
    let owner = session_id.is_some();
    let seed =
        cookie(headers, CSRF).filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()));
    let fresh = seed.is_none();
    let seed = seed.map(str::to_owned).unwrap_or_else(random);
    let token = |binding: &str| {
        hex::encode(
            mac(&app.key, &[CSRF, binding, &seed])
                .finalize()
                .into_bytes(),
        )
    };
    let browser_csrf = token("guest");
    let csrf = if owner {
        token(&app.owner_binding)
    } else {
        browser_csrf.clone()
    };
    let secure = request.uri().scheme_str() == Some("https")
        || (app.forwarded
            && last_forwarded(headers, "x-forwarded-proto")
                .is_some_and(|v| v.eq_ignore_ascii_case("https")));
    let host = header(headers, "host")
        .parse::<axum::http::uri::Authority>()
        .ok();
    let origin = format!(
        "{}://{}",
        if secure { "https" } else { "http" },
        host.as_ref().map(|h| h.as_str()).unwrap_or("localhost")
    );
    let peer = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|addr| addr.ip());
    let client_ip = if app.forwarded {
        forwarded_ip(headers).or(peer)
    } else {
        peer
    };
    let original = request
        .extensions()
        .get::<OriginalUri>()
        .map_or(request.uri(), |u| &u.0);
    let ctx = Client {
        browser_csrf,
        session_id,
        csrf,
        lang: language(headers),
        nonce: random(),
        request_id: format!(
            "00-{}-{:016x}-00",
            uuid::Uuid::new_v4().simple(),
            rand::random::<u64>()
        ),
        uri: original
            .path_and_query()
            .map_or("/", |v| v.as_str())
            .to_owned(),
        origin,
        hx: header(headers, "hx-request") == "true",
        secure,
    };
    request.extensions_mut().insert(ctx.clone());
    let path = request.uri().path();
    let owner_route = matches!(path, "/" | "/upload") || path.starts_with("/drops/");
    let web_page = path != "/api/upload";
    let mut response = if let Some(err) = auth_error {
        HttpError::Internal(err).into_response()
    } else if owner_route && !ctx.owner() {
        if path == "/upload" && request.method() == axum::http::Method::POST {
            crate::upload::discard_in_flight(request);
        }
        crate::pages::challenge(&ctx)
    } else {
        next.run(request).await
    };
    let status = response.status();
    if status.is_server_error() {
        let ip = client_ip.map_or_else(|| "unknown".to_owned(), |ip| ip.to_string());
        if let Some(err) = response.extensions().get::<Arc<anyhow::Error>>() {
            eprintln!("request failed id={} client={ip}: {err:#}", ctx.request_id);
        } else {
            eprintln!(
                "request failed id={} client={ip} status={}",
                ctx.request_id,
                response.status()
            );
        }
    }
    // Keep API and byte-range responses intact, as well as the 401 unlock form.
    if (status.is_server_error()
        || (web_page
            && status.is_client_error()
            && !matches!(
                status,
                StatusCode::RANGE_NOT_SATISFIABLE
                    | StatusCode::PRECONDITION_FAILED
                    | StatusCode::UNAUTHORIZED
            )
            && !response.headers().contains_key(header::CONTENT_TYPE)))
        && let Ok(error) = app
            .render(
                &ctx,
                "error",
                serde_json::json!({"request_id":ctx.request_id, "status":status.as_u16()}),
                &Default::default(),
            )
            .await
    {
        response.headers_mut().remove(header::CONTENT_LENGTH);
        response.headers_mut().extend(error.headers().clone());
        *response.body_mut() = error.into_body();
    }
    // Requests are authorized at admission. Only renew when the response is ready.
    if let Some(id) = &ctx.session_id
        && !session_cookie_set(response.headers())
        && let Err(err) = app.renew(&mut response, &ctx, id).await
    {
        eprintln!("session renewal failed id={}: {err:#}", ctx.request_id);
    }
    if fresh {
        add_cookie(&mut response, &ctx, CSRF, &seed, None);
    }
    let heads = response.headers_mut();
    heads.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    heads.insert("cache-control", HeaderValue::from_static("no-store"));
    heads.insert(
        "content-language",
        HeaderValue::from_str(&ctx.lang).unwrap(),
    );
    if secure {
        heads.insert(
            "strict-transport-security",
            HeaderValue::from_static("max-age=2592000"),
        );
    }
    heads.insert("content-security-policy",HeaderValue::from_str(&format!("default-src 'self'; script-src 'self' 'nonce-{}'; style-src 'self' 'unsafe-inline'; img-src 'self' blob:; media-src 'self' blob:; object-src 'none'; frame-ancestors 'self'; base-uri 'self'",ctx.nonce)).unwrap());
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forwarded_ip_uses_only_the_last_hop_of_the_last_line() {
        let mut headers = HeaderMap::new();
        headers.append("x-forwarded-for", HeaderValue::from_static("192.0.2.1"));
        headers.append(
            "x-forwarded-for",
            HeaderValue::from_static("192.0.2.2, 192.0.2.3:8080"),
        );
        assert_eq!(forwarded_ip(&headers), Some("192.0.2.3".parse().unwrap()));
        headers.append("x-forwarded-for", HeaderValue::from_static("unknown"));
        assert_eq!(forwarded_ip(&headers), None);
    }

    #[test]
    fn language_compares_all_lines_and_prefers_the_cookie() {
        let mut headers = HeaderMap::new();
        headers.append(
            header::ACCEPT_LANGUAGE,
            HeaderValue::from_static("en;q=0.2"),
        );
        headers.append(
            header::ACCEPT_LANGUAGE,
            HeaderValue::from_static("fr, ko-KR;q=0.8"),
        );
        assert_eq!(language(&headers), "ko");
        headers.append(
            header::COOKIE,
            HeaderValue::from_static(".AspNetCore.Culture=c%3Den%7Cuic%3Den"),
        );
        assert_eq!(language(&headers), "en");
        headers.append(
            header::COOKIE,
            HeaderValue::from_static("teledrop.language=ko"),
        );
        assert_eq!(language(&headers), "ko");
    }

    #[test]
    fn session_updates_respect_explicit_login_and_logout_cookies_only() {
        for cookie in [
            "teledrop.owner=ticket; Path=/",
            "teledrop.owner=; Max-Age=0",
        ] {
            let mut headers = HeaderMap::new();
            headers.append(
                header::SET_COOKIE,
                HeaderValue::from_static("teledrop.owner.other=abc"),
            );
            assert!(!session_cookie_set(&headers));
            headers.append(header::SET_COOKIE, HeaderValue::from_static(cookie));
            assert!(session_cookie_set(&headers));
        }
    }

    #[test]
    fn owner_activity_renews_for_fifteen_minutes_but_unlocks_keep_their_own_deadline() {
        let key = [1; 32];
        let start = 1_700_000_000;
        let owner = ticket(&key, SESSION, "owner", start);
        let valid = |value: &str, elapsed| {
            issued(
                &key,
                SESSION,
                "owner",
                value,
                OWNER_IDLE_SECONDS,
                start + elapsed,
            )
            .is_some()
        };
        assert!(valid(&owner, 899));
        assert!(!valid(&owner, 900));
        let renewed = ticket(&key, SESSION, "owner", start + 899);
        assert!(valid(&renewed, 900));
        assert!(valid(&renewed, 1798));
        assert!(!valid(&renewed, 1799));

        let grant = ticket(&key, "unlock", "file", start);
        let unlocked = |elapsed| {
            issued(
                &key,
                "unlock",
                "file",
                &grant,
                UNLOCK_SECONDS,
                start + elapsed,
            )
            .is_some()
        };
        assert!(unlocked(3599));
        assert!(!unlocked(3600));
    }

    #[test]
    fn tickets_bind_purpose_credentials_key_and_expiration() {
        let now = Utc::now().timestamp();
        let key = [7; 32];
        let valid = ticket(&key, SESSION, "first", now - 10);
        assert_eq!(
            issued(&key, SESSION, "first", &valid, OWNER_IDLE_SECONDS, now),
            Some(now - 10)
        );
        for (purpose, binding) in [(SESSION, "second"), ("teledrop.unlock.demo", "first")] {
            assert!(issued(&key, purpose, binding, &valid, OWNER_IDLE_SECONDS, now).is_none());
        }
        assert!(issued(&[8; 32], SESSION, "first", &valid, OWNER_IDLE_SECONDS, now).is_none());
        for date in [now - OWNER_IDLE_SECONDS, now + 600] {
            assert!(
                issued(
                    &key,
                    SESSION,
                    "first",
                    &ticket(&key, SESSION, "first", date),
                    OWNER_IDLE_SECONDS,
                    now,
                )
                .is_none()
            );
        }
        for invalid in ["", "x.000", "123.", "9223372036854775808.ff"] {
            assert!(issued(&key, SESSION, "first", invalid, OWNER_IDLE_SECONDS, now).is_none());
        }
    }

    #[test]
    fn verifier_accepts_four_lane_hashes_and_uses_the_full_password() {
        // Independent Node.js Argon2id fixture, including whitespace and a NUL byte.
        let encoded = "$argon2id$v=19$m=65536,t=3,p=4$dGVsZWRyb3AtZml4dHVyZQ$GaMSMwP7fe7EMqRedyCmx/3ZaiCu7Fl0bCxZGXl9vHI";
        assert!(verify(encoded, " 앞\0한글 🔑 "));
        assert!(!verify(encoded, " 앞"));
        assert!(!verify(encoded, " 앞\0한글 🔑"));
    }

    #[test]
    fn verifier_rejects_invalid_or_unsupported_phc_strings() {
        let encoded = "$argon2id$v=19$m=65536,t=3,p=4$dGVsZWRyb3AtZml4dHVyZQ$y8skk5o36Qx9brxsai6nRt4fx1r3cmSbvMz8UjZNnGw";
        for input in [
            format!("{encoded}\0trailing"),
            encoded.replace("argon2id", "argon2i"),
            encoded.replace("v=19", "v=42"),
            encoded.replace("p=4", "p=0"),
            encoded.rsplit_once('$').unwrap().0.to_owned(),
        ] {
            assert!(!verify(&input, "password"));
        }
    }

    #[test]
    fn argon2id_hashes_match_existing_credentials_and_are_salted() {
        let password = "test-비밀번호 $";
        let hash1 = hash(password).unwrap();
        let hash2 = hash(password).unwrap();
        assert_ne!(hash1, hash2);
        assert!(hash1.starts_with("$argon2id$v=19$m=65536,t=3,p=1$"));
        assert!(verify(&hash1, password));
        assert!(!verify(&hash1, "wrong"));
        assert!(!verify("invalid", password));
    }
}
