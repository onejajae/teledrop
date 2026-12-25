use anyhow::{Context, Result, ensure};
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

pub fn database() -> Result<PathBuf> {
    let path = env::var_os("TELEDROP_DATABASE").unwrap_or_else(|| "share/database.db".into());
    ensure!(!path.is_empty(), "TELEDROP_DATABASE must be a file path");
    Ok(path.into())
}

pub fn forwarded_headers_enabled() -> bool {
    env::var_os("TELEDROP_FORWARDED_HEADERS")
        .is_some_and(|value| value.eq_ignore_ascii_case("true"))
}
