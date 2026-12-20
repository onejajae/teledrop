use anyhow::{Context, Result, bail, ensure};
use rusqlite::OpenFlags;
use std::{env, path::PathBuf};

pub fn upload_limit() -> Result<Option<usize>> {
    let Some(value) = env::var_os("MAX_UPLOAD_BYTES") else {
        return Ok(None);
    };
    let limit = value
        .to_str()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|n| *n > 0 && *n <= i64::MAX as usize)
        .context("MAX_UPLOAD_BYTES must be a positive byte count or unset")?;
    Ok(Some(limit))
}

pub fn database() -> Result<(PathBuf, OpenFlags)> {
    if let Some(path) = env::var_os("TELEDROP_DATABASE") {
        ensure!(!path.is_empty(), "TELEDROP_DATABASE must be a file path");
        return Ok((path.into(), OpenFlags::default()));
    }
    if let Some(value) = env::var_os("ConnectionStrings__DefaultConnection") {
        return connection_string(value.to_str().context("Expected UTF-8 connection string")?)
            .context("Invalid ConnectionStrings__DefaultConnection");
    }
    // The database path is relative to the working directory, independently of SHARE_DIRECTORY.
    Ok(("share/database.db".into(), OpenFlags::default()))
}

pub fn forwarded_headers_enabled() -> bool {
    env::var_os("TELEDROP_FORWARDED_HEADERS")
        .or_else(|| env::var_os("ASPNETCORE_FORWARDEDHEADERS_ENABLED"))
        .is_some_and(|value| value.eq_ignore_ascii_case("true"))
}

// SQLite connection string values can contain semicolons and doubled quote characters.
fn connection_string(mut input: &str) -> Result<(PathBuf, OpenFlags)> {
    let mut path = None;
    let mut flags = OpenFlags::default();
    loop {
        input = input.trim_start_matches(|c: char| c == ';' || c.is_whitespace());
        if input.is_empty() {
            break;
        }
        let (key, rest) = input.split_once('=').context("Expected key=value")?;
        ensure!(!key.contains(';'), "Invalid connection string key");
        let rest = rest.trim_start();
        let value;
        if let Some(quote @ ('"' | '\'')) = rest.chars().next() {
            input = &rest[1..];
            let mut quoted = String::new();
            loop {
                let (part, tail) = input
                    .split_once(quote)
                    .context("Unterminated quoted value")?;
                quoted.push_str(part);
                if let Some(tail) = tail.strip_prefix(quote) {
                    quoted.push(quote);
                    input = tail;
                } else {
                    input = tail.trim_start();
                    ensure!(
                        input.is_empty() || input.starts_with(';'),
                        "Invalid quoted value"
                    );
                    break;
                }
            }
            value = quoted;
        } else {
            let (part, tail) = rest.split_once(';').unwrap_or((rest, ""));
            input = tail;
            value = part.trim().to_owned();
        }
        match key.trim().to_ascii_lowercase().as_str() {
            "data source" | "datasource" | "filename" => path = Some(value),
            "mode" => match value.to_ascii_lowercase().as_str() {
                "readwrite" => flags.remove(OpenFlags::SQLITE_OPEN_CREATE),
                "readwritecreate" => flags.insert(OpenFlags::SQLITE_OPEN_CREATE),
                "readonly" => bail!("Mode=ReadOnly cannot initialize a writable Teledrop database"),
                _ => bail!("Unsupported SQLite mode. Use ReadWrite or ReadWriteCreate"),
            },
            "cache" => {
                flags.remove(
                    OpenFlags::SQLITE_OPEN_SHARED_CACHE | OpenFlags::SQLITE_OPEN_PRIVATE_CACHE,
                );
                match value.to_ascii_lowercase().as_str() {
                    "default" => (),
                    "shared" => flags.insert(OpenFlags::SQLITE_OPEN_SHARED_CACHE),
                    "private" => flags.insert(OpenFlags::SQLITE_OPEN_PRIVATE_CACHE),
                    _ => bail!("Unsupported SQLite cache setting"),
                }
            }
            _ => bail!("Only Data Source, Mode and Cache are supported"),
        }
    }
    let path = path
        .filter(|s| !s.is_empty())
        .context("Expected a non-empty Data Source")?;
    Ok((path.into(), flags))
}

pub fn listen_addresses(args: &[String]) -> Result<Vec<String>> {
    let urls = match args {
        [] => {
            if let Ok(addr) = env::var("TELEDROP_LISTEN") {
                return Ok(vec![addr]);
            }
            let Ok(urls) = env::var("ASPNETCORE_URLS") else {
                return Ok(vec!["0.0.0.0:8080".into()]);
            };
            urls
        }
        [flag, value] if flag.eq_ignore_ascii_case("--urls") => value.clone(),
        [arg] if arg.to_ascii_lowercase().starts_with("--urls=") => arg[7..].to_owned(),
        _ => bail!("Usage: teledrop [--urls URLS | hash-password [--stdin]]"),
    };
    parse_urls(&urls)
}

fn parse_urls(urls: &str) -> Result<Vec<String>> {
    let mut addresses = Vec::new();
    for url in urls.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        let (scheme, authority) = url.split_once("://").context("Expected http://host:port")?;
        ensure!(
            scheme.eq_ignore_ascii_case("http"),
            "Only HTTP listeners are supported. Terminate HTTPS at the reverse proxy."
        );
        let authority = authority.strip_suffix('/').unwrap_or(authority);
        ensure!(
            !authority.contains(['/', '?', '#', '@']),
            "Expected http://host:port"
        );
        let (host, port) = if authority.ends_with(']') {
            (authority, 80)
        } else if let Some((host, port)) = authority.rsplit_once(':') {
            (host, port.parse::<u16>().context("Invalid HTTP port")?)
        } else {
            (authority, 80)
        };
        ensure!(!host.is_empty(), "Expected a hostname");
        let host = match host {
            "+" | "*" => "0.0.0.0",
            name if name.eq_ignore_ascii_case("localhost") => "127.0.0.1",
            name => name,
        };
        addresses.push(format!("{host}:{port}"));
    }
    ensure!(!addresses.is_empty(), "Expected at least one HTTP URL");
    Ok(addresses)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqlite_paths_preserve_quoted_separators_and_escapes() {
        for (cs, expected) in [
            (r#"Data Source="dir/a;b.db"; Cache=Shared"#, "dir/a;b.db"),
            ("Filename = 'it''s a.db' ;", "it's a.db"),
            ("Cache=Private;DataSource= a=b.db ", "a=b.db"),
        ] {
            assert_eq!(connection_string(cs).unwrap().0, PathBuf::from(expected));
        }
        for cs in [
            "Cache=Shared",
            "Data Source=",
            "Data Source='bad",
            "Filename='db'junk",
            "Data Source=db; Mode=ReadOnly",
            "Mode=Memory; Filename=db",
            "Data Source=db; Unknown=true",
            "Data Source=db; Cache=unrecognized",
        ] {
            assert!(connection_string(cs).is_err());
        }
    }

    #[test]
    fn connection_options_survive_parsing() {
        let (_, flags) =
            connection_string("Mode=readwrite; Data Source=db; CACHE=Private").unwrap();
        assert!(!flags.contains(OpenFlags::SQLITE_OPEN_CREATE));
        assert!(flags.contains(OpenFlags::SQLITE_OPEN_PRIVATE_CACHE));
        let (_, flags) =
            connection_string("FileName=db;Mode=ReadWriteCreate;Cache=Shared").unwrap();
        assert!(
            flags.contains(OpenFlags::SQLITE_OPEN_CREATE | OpenFlags::SQLITE_OPEN_SHARED_CACHE)
        );
    }

    #[test]
    fn legacy_urls_support_wildcards_ipv6_and_multiple_listeners() {
        assert_eq!(
            parse_urls("http://+:8080;http://[::1]:9090/;http://localhost:8000").unwrap(),
            ["0.0.0.0:8080", "[::1]:9090", "127.0.0.1:8000"]
        );
        for bad in [
            "https://127.0.0.1:443",
            "http://host:65536",
            "http://host/path",
            "",
        ] {
            assert!(parse_urls(bad).is_err());
        }
    }
}
