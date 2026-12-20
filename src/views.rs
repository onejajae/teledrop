use crate::{App, Fields, HttpResult, security::Client};
use axum::response::{Html, IntoResponse, Response};
use chrono::{Local, NaiveDateTime};
use include_dir::{Dir, include_dir};
use minijinja::{Environment, State, Value};
use serde_json::{Value as Json, json};
use std::{collections::HashMap, sync::LazyLock};

static TEMPLATES: Dir = include_dir!("$CARGO_MANIFEST_DIR/templates");
static CATALOGS: LazyLock<HashMap<String, HashMap<String, String>>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../locales/ui.json")).expect("translation catalogs")
});
fn translate(lang: &str, key: &str) -> String {
    CATALOGS
        .get(lang)
        .and_then(|c| c.get(key))
        .map_or(key, String::as_str)
        .to_owned()
}
pub fn encode(value: &str) -> String {
    use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
    const URL_COMPONENT: &percent_encoding::AsciiSet = &NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'.')
        .remove(b'_')
        .remove(b'~');
    utf8_percent_encode(value, URL_COMPONENT).to_string()
}
pub fn preview(mime: &str) -> &'static str {
    let Ok(mime) = mime.trim().parse::<mime::Mime>() else {
        return "None";
    };
    match mime.essence_str() {
        "image/svg+xml" => "None",
        "application/pdf" => "Pdf",
        "text/plain" => "Text",
        _ => match mime.type_().as_str() {
            "image" => "Image",
            "video" => "Video",
            "audio" => "Audio",
            _ => "None",
        },
    }
}
fn grouped(n: i64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',')
        }
        out.push(ch);
    }
    out
}
fn file_size(bytes: i64) -> String {
    if bytes < 1024 {
        return format!("{} B", grouped(bytes));
    }
    let mut value = bytes as f64;
    let mut unit = "B";
    for next in ["KB", "MB", "GB", "TB"] {
        if value < 1024. {
            break;
        }
        value /= 1024.;
        unit = next;
    }
    format!(
        "{} {unit}",
        format!("{value:.2}")
            .trim_end_matches('0')
            .trim_end_matches('.')
    )
}
// Stored UTC timestamps can have different levels of fractional precision.
fn upload_time(raw: &str) -> Value {
    let normalized = raw.trim_end_matches('Z').replace('T', " ");
    let Ok(utc) = NaiveDateTime::parse_from_str(&normalized, "%Y-%m-%d %H:%M:%S%.f") else {
        return Value::from_serialize(
            json!({"iso":raw, "utc":raw, "local_short":raw, "local_full":raw}),
        );
    };
    let local = utc.and_utc().with_timezone(&Local);
    Value::from_serialize(json!({
        "iso": format!("{}.{:07}Z", utc.format("%Y-%m-%dT%H:%M:%S"), utc.and_utc().timestamp_subsec_nanos() / 100),
        "utc": utc.format("%Y-%m-%d %H:%M:%SZ").to_string(),
        "local_short": local.format("%Y-%m-%d %H:%M").to_string(),
        "local_full": local.format("%Y-%m-%d %H:%M:%S").to_string(),
    }))
}

pub fn environment(aliases: HashMap<String, String>) -> anyhow::Result<Environment<'static>> {
    let mut env = Environment::new();
    for file in TEMPLATES
        .files()
        .filter(|f| f.path().extension().is_some_and(|e| e == "html"))
    {
        env.add_template(file.path().to_str().unwrap(), file.contents_utf8().unwrap())?;
    }
    env.set_formatter(|out, state, value| {
        if value.is_none() {
            Ok(())
        } else {
            minijinja::escape_formatter(out, state, value)
        }
    });
    env.add_global("catalogs", Value::from_serialize(&*CATALOGS));
    env.add_global(
        "levels",
        Value::from_serialize(
            json!({"Private":"EyeSlashOutline","Public":"GlobeOutline","Password":"LockOutline"}),
        ),
    );
    env.add_global(
        "sorts",
        Value::from_serialize([
            ["created_at", "Sort.Date"],
            ["name", "Sort.Name"],
            ["size", "Sort.Size"],
        ]),
    );
    let icons: HashMap<String, String> =
        serde_json::from_str(include_str!("../templates/icons.json"))?;
    env.add_function("icon", move |name: String| {
        Value::from_safe_string(icons.get(&name).cloned().unwrap_or_default())
    });
    env.add_function("asset", move |path: String| {
        aliases.get(&path).cloned().unwrap_or(path)
    });
    env.add_filter("json_attr", |v: Value| {
        serde_json::to_string(&v).unwrap_or_default()
    });
    env.add_function(
        "list_query",
        |search: String, sort: String, direction: String, page: i64| {
            format!(
                "search={}&sort={}&direction={}&pageNumber={page}",
                encode(&search),
                encode(&sort),
                encode(&direction)
            )
        },
    );
    env.add_function(
        "t",
        |state: &State, key: Option<String>, args: Option<Vec<Value>>| {
            let lang = state.lookup("lang").unwrap_or_default();
            let mut message = translate(lang.as_str().unwrap_or("en"), &key.unwrap_or_default());
            if let Some(args) = args {
                for (i, arg) in args.into_iter().enumerate() {
                    let text = arg.as_i64().map(grouped).unwrap_or_else(|| arg.to_string());
                    message = message.replace(&format!("{{{i}}}"), &text);
                }
            }
            message
        },
    );
    env.add_function("preview_kind", |s: String| preview(&s));
    env.add_function("file_icon", crate::icons::file_icon);
    env.add_function("file_size", file_size);
    env.add_function("grouped", grouped);
    env.add_function("upload_time", upload_time);
    Ok(env)
}

impl App {
    pub async fn render(
        &self,
        ctx: &Client,
        page: &str,
        mut vars: Json,
        query: &Fields,
    ) -> HttpResult<Response> {
        let slug = vars["slug"]
            .as_str()
            .or_else(|| vars["drop"]["slug"].as_str())
            .or_else(|| query.get("currentSlug").map(String::as_str))
            .unwrap_or("")
            .to_owned();
        let key = match page {
            "home" => "Home",
            "login" => "Login",
            "error" => "Error",
            "public" if vars["locked"] == true => "Password.Enter",
            _ => "",
        };
        let title = if key.is_empty() {
            vars["drop"]["name"].as_str().unwrap_or("").to_string()
        } else {
            translate(&ctx.lang, key)
        };
        let full = !matches!(page, "list" | "change")
            && !(ctx.hx && matches!(page, "home" | "detail" | "public"));
        let mut base = json!({
            "page": page,
            "full": full,
            "title": title,
            "title_key": key,
            "lang": ctx.lang,
            "owner": ctx.owner,
            "csrf": ctx.csrf,
            "origin": ctx.origin,
            "uri": ctx.uri,
            "nonce": ctx.nonce,
            "current_slug": slug,
            "slug": slug,
            "slug_input": slug,
            "inline_url": format!("/d/{}?inline=true", encode(&slug)),
            "password_error": "",
            "slug_error": "",
            "part": ""
        });
        if ctx.owner && (page == "list" || full && !matches!(page, "login" | "error")) {
            let search = query.get("search").map_or("", |s| s.trim());
            let (sort, sort_key) = match query.get("sort").map(String::as_str) {
                Some("name") => ("name", "Sort.Name"),
                Some("size") => ("size", "Sort.Size"),
                _ => ("created_at", "Sort.Date"),
            };
            let direction = if query.get("direction").is_some_and(|s| s == "asc") {
                "asc"
            } else {
                "desc"
            };
            let list = self
                .store
                .list(
                    search.to_owned(),
                    sort,
                    direction,
                    query
                        .get("pageNumber")
                        .and_then(|p| p.trim().parse::<i32>().ok())
                        .map_or(1, i64::from),
                )
                .await?;
            base["list_state"] = json!({
                "search": search,
                "sort": sort,
                "direction": direction,
                "pageNumber": list.page,
            });
            base["list"] = json!(list);
            base["sort"] = json!(sort);
            base["sortKey"] = json!(sort_key);
            base["direction"] = json!(direction);
            base["directionKey"] = json!(if direction == "asc" {
                "Sort.Ascending"
            } else {
                "Sort.Descending"
            });
            base["search"] = json!(search);
            base["list_page"] = json!(if slug.is_empty() {
                "/".into()
            } else {
                format!("/drops/{}", encode(&slug))
            });
        }
        if let Some(obj) = vars.as_object_mut() {
            base.as_object_mut().unwrap().append(obj);
        }
        let template = if full {
            "layout.html".into()
        } else {
            format!("{page}.html")
        };
        let body = self
            .views
            .get_template(&template)
            .and_then(|t| t.render(base))
            .map_err(anyhow::Error::from)?;
        Ok(Html(body).into_response())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn localized_catalogs_have_nonempty_values_and_matching_placeholders() {
        fn placeholders(message: &str) -> Vec<&str> {
            let mut slots = message
                .split('{')
                .skip(1)
                .filter_map(|s| s.split_once('}').map(|(n, _)| n))
                .filter(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
                .collect::<Vec<_>>();
            slots.sort_unstable();
            slots
        }
        let en = &CATALOGS["en"];
        let ko = &CATALOGS["ko"];
        assert_eq!(en.len(), ko.len());
        for (key, english) in en {
            let korean = ko
                .get(key)
                .unwrap_or_else(|| panic!("Missing Korean translation for {key}"));
            assert!(
                !english.trim().is_empty() && !korean.trim().is_empty(),
                "{key}"
            );
            assert_eq!(placeholders(english), placeholders(korean), "{key}");
        }
        assert_eq!(translate("en", "Login"), "Sign in");
        assert_eq!(translate("ko", "Login"), "로그인");
        assert_eq!(translate("ko", "Unknown.Key"), "Unknown.Key");
    }

    #[test]
    fn size_labels_keep_grouping_binary_thresholds_and_rounding() {
        for (bytes, label) in [
            (0, "0 B"),
            (1023, "1,023 B"),
            (1024, "1 KB"),
            (1536, "1.5 KB"),
            (1048575, "1024 KB"),
            (1_i64 << 50, "1024 TB"),
        ] {
            assert_eq!(file_size(bytes), label);
        }
    }

    #[test]
    fn preview_uses_parsed_mime_and_never_an_extension() {
        for (media, kind) in [
            (" image/png ", "Image"),
            ("IMAGE/AVIF", "Image"),
            ("IMAGE/JPEG; charset=binary", "Image"),
            ("image/x-custom", "Image"),
            ("VIDEO/WEBM; codecs=vp8", "Video"),
            ("APPLICATION/PDF; charset=binary", "Pdf"),
            ("IMAGE/SVG+XML; charset=utf-8", "None"),
            ("text/plain; charset=utf-8", "Text"),
            ("application/pdf; =", "None"),
            ("application/pdf; charset=binary", "Pdf"),
            ("video/webm", "Video"),
            ("audio/ogg", "Audio"),
            ("text/plain", "Text"),
            ("image/svg+xml", "None"),
            ("text/html", "None"),
            ("demo.jpg", "None"),
            ("", "None"),
        ] {
            assert_eq!(preview(media), kind, "{media}");
        }
    }
}
