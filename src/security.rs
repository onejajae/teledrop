use crate::App;
use argon2::{
    Algorithm, Argon2, Params, PasswordHash, PasswordHasher, PasswordVerifier, Version,
    password_hash::{SaltString, rand_core::OsRng},
};
use axum::{
    extract::{Request, State},
    http::{HeaderMap, HeaderValue, header},
    middleware::Next,
    response::Response,
};
use chrono::Utc;
use hmac::{Hmac, Mac};
use rand::RngCore;
use sha2::{Digest, Sha256};
use std::io::{self, BufRead, IsTerminal};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

pub const SESSION: &str = "teledrop.owner";
pub const CSRF: &str = "teledrop.csrf";
const MONTH: i64 = 30 * 86400;
pub fn hash(password: &str) -> anyhow::Result<String> {
    let argon = Argon2::new(
        Algorithm::Argon2id,
        Version::V0x13,
        Params::new(65536, 3, 1, None)?,
    );
    Ok(argon
        .hash_password(password.as_bytes(), &SaltString::generate(&mut OsRng))?
        .to_string())
}
pub fn verify(encoded: &str, password: &str) -> bool {
    PasswordHash::new(encoded).is_ok_and(|parsed| {
        parsed.algorithm.as_str() == "argon2id"
            && Argon2::default()
                .verify_password(password.as_bytes(), &parsed)
                .is_ok()
    })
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
    OsRng.fill_bytes(&mut bytes);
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
fn issued(key: &[u8], purpose: &str, binding: &str, value: &str, lifetime: i64) -> Option<i64> {
    let (date, sig) = value.split_once('.')?;
    let t = date.parse::<i64>().ok()?;
    let age = Utc::now().timestamp().checked_sub(t)?;
    if !(0..lifetime).contains(&age) {
        return None;
    }
    mac(key, &[purpose, binding, date])
        .verify_slice(&hex::decode(sig).ok()?)
        .ok()?;
    Some(t)
}
impl App {
    pub fn session(&self, res: &mut Response, ctx: &Client) {
        add_cookie(
            res,
            ctx,
            SESSION,
            &ticket(
                &self.key,
                SESSION,
                &self.owner_binding,
                Utc::now().timestamp(),
            ),
            Some(MONTH),
        );
    }
    pub fn grant(&self, res: &mut Response, ctx: &Client, slug: &str, hash: &str) {
        let name = format!("teledrop.unlock.{slug}");
        add_cookie(
            res,
            ctx,
            &name,
            &ticket(&self.key, &name, hash, Utc::now().timestamp()),
            Some(3600),
        );
    }
    pub fn unlocked(&self, headers: &HeaderMap, slug: &str, hash: &str) -> bool {
        let name = format!("teledrop.unlock.{slug}");
        cookie(headers, &name)
            .and_then(|value| issued(&self.key, &name, hash, value, 3600))
            .is_some()
    }
}

#[derive(Clone)]
pub struct Client {
    pub owner: bool,
    pub csrf: String,
    pub lang: String,
    pub nonce: String,
    pub uri: String,
    pub origin: String,
    pub hx: bool,
    pub secure: bool,
}
impl Client {
    pub fn valid_csrf(&self, token: &str) -> bool {
        equal(&self.csrf, token)
    }
}
fn language(headers: &HeaderMap) -> String {
    if let Some(v) = cookie(headers, ".AspNetCore.Culture") {
        let v = percent_encoding::percent_decode_str(v).decode_utf8_lossy();
        for (lang, encoded) in [("ko", "c=ko|uic=ko"), ("en", "c=en|uic=en")] {
            if v == encoded {
                return lang.into();
            }
        }
    }
    let mut best = (0.0, "en");
    for item in header(headers, "accept-language").split(',') {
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
pub async fn middleware(State(app): State<App>, mut request: Request, next: Next) -> Response {
    let headers = request.headers();
    let login = cookie(headers, SESSION)
        .and_then(|s| issued(&app.key, SESSION, &app.owner_binding, s, MONTH));
    let invalid_session = login.is_none() && cookie(headers, SESSION).is_some();
    let seed =
        cookie(headers, CSRF).filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()));
    let fresh = seed.is_none();
    let seed = seed.map(str::to_owned).unwrap_or_else(random);
    let binding = if login.is_some() {
        &app.owner_binding
    } else {
        "guest"
    };
    let csrf = hex::encode(
        mac(&app.key, &[CSRF, binding, &seed])
            .finalize()
            .into_bytes(),
    );
    let secure = request.uri().scheme_str() == Some("https")
        || (app.forwarded
            && header(headers, "x-forwarded-proto")
                .rsplit(',')
                .next()
                .is_some_and(|v| v.trim() == "https"));
    let host = header(headers, "host")
        .parse::<axum::http::uri::Authority>()
        .ok();
    let origin = format!(
        "{}://{}",
        if secure { "https" } else { "http" },
        host.as_ref().map(|h| h.as_str()).unwrap_or("localhost")
    );
    let ctx = Client {
        owner: login.is_some(),
        csrf,
        lang: language(headers),
        nonce: random(),
        uri: request.uri().to_string(),
        origin,
        hx: header(headers, "hx-request") == "true",
        secure,
    };
    request.extensions_mut().insert(ctx.clone());
    let path = request.uri().path();
    let owner_route = matches!(path, "/" | "/upload") || path.starts_with("/drops/");
    let mut response = if owner_route && !ctx.owner {
        crate::pages::challenge(&ctx)
    } else {
        next.run(request).await
    };
    if response.status().is_server_error()
        && let Ok(mut error) = app
            .render(
                &ctx,
                "error",
                serde_json::json!({"request_id":ctx.nonce}),
                &Default::default(),
            )
            .await
    {
        *error.status_mut() = response.status();
        response = error;
    }
    if invalid_session
        && !response
            .headers()
            .get_all(header::SET_COOKIE)
            .iter()
            .any(|v| v.as_bytes().starts_with(SESSION.as_bytes()))
    {
        add_cookie(&mut response, &ctx, SESSION, "", Some(0));
    }
    if fresh {
        add_cookie(&mut response, &ctx, CSRF, &seed, None);
    }
    if login.is_some_and(|t| Utc::now().timestamp() - t > MONTH / 2)
        && !response
            .headers()
            .get_all(header::SET_COOKIE)
            .iter()
            .any(|v| v.as_bytes().starts_with(SESSION.as_bytes()))
    {
        app.session(&mut response, &ctx);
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
    fn tickets_bind_purpose_credentials_key_and_expiration() {
        let now = Utc::now().timestamp();
        let key = [7; 32];
        let valid = ticket(&key, SESSION, "first", now - 10);
        assert_eq!(
            issued(&key, SESSION, "first", &valid, MONTH),
            Some(now - 10)
        );
        for (purpose, binding) in [(SESSION, "second"), ("teledrop.unlock.demo", "first")] {
            assert!(issued(&key, purpose, binding, &valid, MONTH).is_none());
        }
        assert!(issued(&[8; 32], SESSION, "first", &valid, MONTH).is_none());
        for date in [now - MONTH, now + 600] {
            assert!(
                issued(
                    &key,
                    SESSION,
                    "first",
                    &ticket(&key, SESSION, "first", date),
                    MONTH
                )
                .is_none()
            );
        }
        for invalid in ["", "x.000", "123.", "9223372036854775808.ff"] {
            assert!(issued(&key, SESSION, "first", invalid, MONTH).is_none());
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
