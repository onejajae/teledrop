use anyhow::{Context, Result, bail};
use rand::{Rng, RngCore};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Serialize;
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use tempfile::TempPath;
use uuid::Uuid;

#[derive(Clone)]
pub struct Store(PathBuf);

#[derive(Debug, Serialize)]
pub struct DropFile {
    pub id: String,
    pub slug: String,
    pub description: Option<String>,
    pub private: bool,
    #[serde(skip)]
    pub password: Option<String>,
    pub favorite: bool,
    pub name: String,
    pub hash: String,
    pub size: i64,
    pub mime: String,
    #[serde(skip)]
    pub location: String,
    pub created: String,
    pub level: &'static str,
}
const COLUMNS: &str = "Id,Slug,Description,IsPrivate,DropPasswordHash,IsFavorite,FileName,FileHash,FileSizeBytes,ContentType,Location,CreatedAt";

fn read_drop(row: &Row<'_>) -> rusqlite::Result<DropFile> {
    let private = row.get(3)?;
    let password: Option<String> = row.get(4)?;
    let level = if private {
        "Private"
    } else if password.is_some() {
        "Password"
    } else {
        "Public"
    };
    Ok(DropFile {
        id: row.get(0)?,
        slug: row.get(1)?,
        description: row.get(2)?,
        private,
        password,
        favorite: row.get(5)?,
        name: row.get(6)?,
        hash: row.get(7)?,
        size: row.get(8)?,
        mime: row.get(9)?,
        location: row.get(10)?,
        created: row.get(11)?,
        level,
    })
}

pub fn blob_path(dir: &Path, location: &str) -> Option<PathBuf> {
    // Locations in existing volumes are opaque basenames. Never expose SQLite or its sidecars.
    if location.is_empty()
        || location.starts_with('.')
        || location.contains(['/', '\\'])
        || location.starts_with("database.db")
    {
        return None;
    }
    Some(dir.join(location))
}

impl Store {
    pub async fn open(path: PathBuf) -> Result<(Self, Vec<u8>)> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        let store = Self(path);
        let key = store
            .run(|db| {
                let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                tx.execute_batch(include_str!("schema.sql"))?;
                let mut key = [0; 32];
                rand::rngs::OsRng.fill_bytes(&mut key);
                tx.execute(
                    "INSERT OR IGNORE INTO TeledropKeys(Id,Secret) VALUES(1,?)",
                    [key.as_slice()],
                )?;
                let key: Vec<u8> =
                    tx.query_row("SELECT Secret FROM TeledropKeys WHERE Id=1", [], |r| {
                        r.get(0)
                    })?;
                anyhow::ensure!(key.len() == 32, "Invalid signing key");
                tx.commit()?;
                Ok(key)
            })
            .await?;
        Ok((store, key))
    }

    pub async fn run<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let path = self.0.clone();
        tokio::task::spawn_blocking(move || {
            let mut db = Connection::open(path)?;
            db.busy_timeout(Duration::from_secs(5))?;
            f(&mut db)
        })
        .await?
    }

    pub async fn lookup(&self, key: String, by_id: bool) -> Result<Option<DropFile>> {
        self.run(move |db| {
            let field = if by_id { "Id" } else { "Slug" };
            Ok(db
                .query_row(
                    &format!("SELECT {COLUMNS} FROM Drops WHERE {field}=?"),
                    [key],
                    read_drop,
                )
                .optional()?)
        })
        .await
    }

    pub async fn list(
        &self,
        search: String,
        sort: &str,
        direction: &str,
        page: i64,
    ) -> Result<List> {
        let column = match sort {
            "name" => "FileName",
            "size" => "FileSizeBytes",
            _ => "CreatedAt",
        };
        let order = if direction == "asc" { "ASC" } else { "DESC" };
        self.run(move |db| {
            let tx = db.transaction()?;
            let term = search.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
            let pattern = format!("%{term}%");
            let filter = "WHERE FileName LIKE ?1 ESCAPE '\\' OR coalesce(Description,'') LIKE ?1 ESCAPE '\\'";
            let count_sql = format!("SELECT count(*) FROM Drops {filter}");
            let count: i64 = tx.query_row(&count_sql, [&pattern], |row| row.get(0))?;
            let pages = ((count + 19) / 20).max(1);
            let page = page.clamp(1, pages);
            let sql = format!(
                "SELECT {COLUMNS} FROM Drops {filter}
                 ORDER BY {column} {order}, Id LIMIT 20 OFFSET ?2"
            );
            let drops = tx.prepare(&sql)?
                .query_map(params![pattern, (page - 1) * 20], read_drop)?
                .collect::<rusqlite::Result<_>>()?;
            Ok(List { drops, count, page, pages })
        }).await
    }

    pub async fn insert(&self, upload: Upload, description: Option<String>) -> Result<DropFile> {
        self.run(move |db| {
            let tx = db.transaction()?;
            let id = Uuid::new_v4().to_string().to_uppercase();
            let location = Uuid::new_v4().simple().to_string();
            let dest = upload.temp.parent().context("upload directory")?.join(&location);
            let mut rng = rand::thread_rng();
            for attempt in 0..24 {
                use crate::words::{ADJECTIVES, NOUNS};
                let adjective = ADJECTIVES[rng.gen_range(0..ADJECTIVES.len())];
                let noun = NOUNS[rng.gen_range(0..NOUNS.len())];
                let mut slug = format!("{adjective}-{noun}");
                if attempt >= 12 {
                    slug.push_str(&format!("-{:08x}", rng.r#gen::<u32>()));
                }
                let changed = tx.execute(
                    "INSERT INTO Drops(Id, Slug, Description, IsPrivate, IsFavorite, FileName,
                                      FileHash, FileSizeBytes, ContentType, Location, CreatedAt)
                     VALUES(?1, ?2, ?3, 1, 0, ?4, ?5, ?6, ?7, ?8, strftime('%Y-%m-%d %H:%M:%f','now'))
                     ON CONFLICT(Slug) DO NOTHING",
                    params![id, slug, description, upload.name, upload.hash, upload.size, upload.mime, location],
                )?;
                if changed == 0 {
                    continue;
                }
                let drop = tx.query_row(
                    &format!("SELECT {COLUMNS} FROM Drops WHERE Id=?"),
                    [id],
                    read_drop,
                )?;
                upload.temp.persist_noclobber(&dest)?;
                if let Err(error) = tx.commit() {
                    if let Err(cleanup) = std::fs::remove_file(&dest) {
                        eprintln!("unable to clean up uncommitted upload: {cleanup}");
                    }
                    return Err(error.into());
                }
                return Ok(drop);
            }
            bail!("Could not allocate a unique slug")
        }).await
    }
}

pub struct Upload {
    pub temp: TempPath,
    pub name: String,
    pub mime: String,
    pub hash: String,
    pub size: i64,
}
#[derive(Serialize)]
pub struct List {
    pub drops: Vec<DropFile>,
    pub count: i64,
    pub page: i64,
    pub pages: i64,
}

pub fn normalize_slug(input: &str) -> Result<String, &'static str> {
    let slug = input.trim().to_ascii_lowercase();
    if slug.is_empty()
        || slug.len() > 64
        || !slug.as_bytes()[0].is_ascii_alphanumeric()
        || !slug.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return Err("Url.Format");
    }
    if matches!(
        slug.as_str(),
        "api"
            | "css"
            | "d"
            | "drops"
            | "error"
            | "index"
            | "js"
            | "login"
            | "logout"
            | "static"
            | "upload"
    ) {
        return Err("Url.Reserved");
    }
    Ok(slug)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn slugs_are_normalized_and_reserved_routes_stay_available() {
        assert_eq!(normalize_slug("  A-b9  "), Ok("a-b9".into()));
        for name in [
            "login", " css ", "DROPS", "api", "error", "index", "d", "js", "logout", "static",
            "upload",
        ] {
            assert_eq!(normalize_slug(name), Err("Url.Reserved"));
        }
        for name in [
            "",
            "a_b",
            "-name",
            "my name",
            "하나",
            "/path",
            "a/b",
            &"x".repeat(65),
        ] {
            assert_eq!(normalize_slug(name), Err("Url.Format"));
        }
        assert!(normalize_slug(&"x".repeat(64)).is_ok());
    }

    #[tokio::test]
    async fn rejected_insert_cleans_up_the_uploaded_file() {
        let directory = tempfile::tempdir().unwrap();
        let (store, _) = Store::open(directory.path().join("database.db"))
            .await
            .unwrap();
        store.run(|db|{db.execute_batch("CREATE TRIGGER reject_drop BEFORE INSERT ON Drops BEGIN SELECT raise(ABORT,'unavailable'); END;")?;Ok(())}).await.unwrap();
        let mut temp = tempfile::NamedTempFile::new_in(&directory).unwrap();
        temp.write_all(b"abc").unwrap();
        let upload = Upload {
            temp: temp.into_temp_path(),
            name: "a.txt".into(),
            mime: "text/plain".into(),
            hash: "abc".into(),
            size: 3,
        };
        assert!(store.insert(upload, None).await.is_err());
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[tokio::test]
    async fn ambiguous_old_ids_abort_the_migration_without_dropping_data() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("database.db");
        {
            let db = Connection::open(&path).unwrap();
            db.execute_batch(include_str!("schema.sql")).unwrap();
            for (id, slug) in [("aabb", "one"), ("AABB", "two")] {
                db.execute("INSERT INTO Drops(Id,Slug,IsPrivate,IsFavorite,FileName,FileHash,FileSizeBytes,ContentType,Location,CreatedAt) VALUES(?,?,1,0,'a','hash',1,'text/plain','loc','2020-01-01')",params![id,slug]).unwrap();
            }
        }
        assert!(Store::open(path.clone()).await.is_err());
        let db = Connection::open(path).unwrap();
        assert_eq!(
            db.query_row("SELECT count(*) FROM Drops", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            2
        );
        assert_eq!(
            db.query_row("SELECT Id FROM Drops WHERE Slug='one'", [], |r| r
                .get::<_, String>(0))
                .unwrap(),
            "aabb"
        );
    }
}
