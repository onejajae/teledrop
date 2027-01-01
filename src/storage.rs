use anyhow::{Context, Result, bail};
use rand::{RngExt, TryRng, rngs::SysRng};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Serialize;
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use tempfile::TempPath;
use uuid::Uuid;

#[derive(Clone)]
pub struct Store {
    path: PathBuf,
}

pub const MAX_DESCRIPTION_UNITS: usize = 4 * 1024 * 1024;

pub fn fits_utf16(text: &str, limit: usize) -> bool {
    text.len() <= limit || text.encode_utf16().count() <= limit
}

pub enum DropAccess {
    Private,
    Public,
    Password { drop_password_hash: String },
}

impl DropAccess {
    pub fn columns(&self) -> (bool, Option<&str>) {
        match self {
            Self::Private => (true, None),
            Self::Public => (false, None),
            Self::Password { drop_password_hash } => (false, Some(drop_password_hash)),
        }
    }
}

fn access_level(private: bool, password_protected: bool) -> &'static str {
    if private {
        "Private"
    } else if password_protected {
        "Password"
    } else {
        "Public"
    }
}

// Only expose the access level to templates, never the password hash.
impl Serialize for DropAccess {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let (private, hash) = self.columns();
        serializer.serialize_str(access_level(private, hash.is_some()))
    }
}

#[derive(Serialize)]
pub struct DropFile {
    pub id: String,
    pub slug: String,
    pub description: Option<String>,
    #[serde(rename = "level")]
    pub access: DropAccess,
    pub favorite: bool,
    pub name: String,
    pub hash: String,
    pub size: i64,
    pub mime: String,
    #[serde(skip)]
    pub location: String,
    pub created: String,
}

#[derive(Clone, Copy)]
pub enum DropQuery {
    Page,
    Download,
    Unlock,
}

// Keep the access decision and file metadata in one snapshot. Only pages render notes.
const SELECT_DROP: &str = "SELECT Id, Slug, CASE WHEN ?2 THEN Description END,
    IsPrivate, DropPasswordHash, IsFavorite, FileName, FileHash, FileSizeBytes,
    ContentType, Location, CreatedAt FROM Drops WHERE Slug=?1";

fn read_drop(row: &Row<'_>) -> rusqlite::Result<DropFile> {
    let access = if row.get(3)? {
        DropAccess::Private
    } else if let Some(drop_password_hash) = row.get(4)? {
        DropAccess::Password { drop_password_hash }
    } else {
        DropAccess::Public
    };
    Ok(DropFile {
        id: row.get(0)?,
        slug: row.get(1)?,
        description: row.get(2)?,
        access,
        favorite: row.get(5)?,
        name: row.get(6)?,
        hash: row.get(7)?,
        size: row.get(8)?,
        mime: row.get(9)?,
        location: row.get(10)?,
        created: row.get(11)?,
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
        let store = Self { path };
        let key = store
            .run(|db| {
                let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                tx.execute_batch(include_str!("schema.sql"))?;
                let mut key = [0; 32];
                SysRng.try_fill_bytes(&mut key)?;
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
        let store = self.clone();
        tokio::task::spawn_blocking(move || {
            let mut db = Connection::open(store.path)?;
            db.busy_timeout(Duration::from_secs(5))?;
            f(&mut db)
        })
        .await?
    }

    pub async fn lookup(&self, slug: String, query: DropQuery) -> Result<Option<DropFile>> {
        self.run(move |db| {
            Ok(db
                .query_row(
                    SELECT_DROP,
                    params![slug, matches!(query, DropQuery::Page)],
                    read_drop,
                )
                .optional()?)
        })
        .await
    }

    pub async fn exists(&self, slug: String) -> Result<bool> {
        self.run(move |db| {
            Ok(db.query_row(
                "SELECT EXISTS(SELECT 1 FROM Drops WHERE Slug=?)",
                [slug],
                |row| row.get(0),
            )?)
        })
        .await
    }

    pub async fn list(&self, sort: &str, direction: &str, page: i64) -> Result<List> {
        let column = match sort {
            "name" => "FileName COLLATE NOCASE",
            "size" => "FileSizeBytes",
            _ => "CreatedAt",
        };
        let order = if direction == "asc" { "ASC" } else { "DESC" };
        self.run(move |db| {
            let tx = db.transaction()?;
            let count: i64 = tx.query_row("SELECT count(*) FROM Drops", [], |row| row.get(0))?;
            const PAGE_SIZE: i64 = 20;
            let pages = ((count + PAGE_SIZE - 1) / PAGE_SIZE).max(1);
            let page = page.clamp(1, pages);
            let offset = (page - 1) * PAGE_SIZE;
            let sql = format!(
                "SELECT Slug,FileName,ContentType,FileSizeBytes,CreatedAt,IsFavorite,
                        IsPrivate,DropPasswordHash IS NOT NULL
                 FROM Drops ORDER BY {column} {order}, Id LIMIT {PAGE_SIZE} OFFSET ?"
            );
            let drops = tx
                .prepare(&sql)?
                .query_map([offset], |row| {
                    Ok(ListItem {
                        slug: row.get(0)?,
                        name: row.get(1)?,
                        mime: row.get(2)?,
                        size: row.get(3)?,
                        created: row.get(4)?,
                        favorite: row.get(5)?,
                        level: access_level(row.get(6)?, row.get(7)?),
                    })
                })?
                .collect::<rusqlite::Result<_>>()?;
            Ok(List {
                drops,
                count,
                page,
                pages,
            })
        })
        .await
    }

    pub async fn insert(
        &self,
        upload: Upload,
        description: Option<String>,
    ) -> Result<StoredUpload> {
        self.run(move |db| {
            let tx = db.transaction()?;
            let id = Uuid::new_v4().to_string();
            let location = Uuid::new_v4().simple().to_string();
            let dest = upload.temp.parent().context("upload directory")?.join(&location);
            let mut rng = rand::rng();
            for attempt in 0..24 {
                use crate::words::{ADJECTIVES, NOUNS};
                let adjective = ADJECTIVES[rng.random_range(0..ADJECTIVES.len())];
                let noun = NOUNS[rng.random_range(0..NOUNS.len())];
                let mut slug = format!("{adjective}-{noun}");
                if attempt >= 12 {
                    slug.push_str(&format!("-{:08x}", rng.random::<u32>()));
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
                upload.temp.persist_noclobber(&dest)?;
                if let Err(error) = tx.commit() {
                    if let Err(cleanup) = std::fs::remove_file(&dest) {
                        eprintln!("unable to clean up uncommitted upload: {cleanup}");
                    }
                    return Err(error.into());
                }
                return Ok(StoredUpload { slug, name: upload.name, size: upload.size });
            }
            bail!("Could not allocate a unique slug")
        }).await
    }
}

pub struct StoredUpload {
    pub slug: String,
    pub name: String,
    pub size: i64,
}

pub struct Upload {
    pub temp: TempPath,
    pub name: String,
    pub mime: String,
    pub hash: String,
    pub size: i64,
}

#[derive(Serialize)]
struct ListItem {
    slug: String,
    name: String,
    mime: String,
    size: i64,
    created: String,
    favorite: bool,
    level: &'static str,
}

#[derive(Serialize)]
pub struct List {
    drops: Vec<ListItem>,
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
        "api" | "css" | "d" | "drops" | "js" | "login" | "logout" | "static" | "upload"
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
    fn access_levels_round_trip_without_exposing_the_hash_to_templates() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("schema.sql")).unwrap();
        for (access, label) in [
            (DropAccess::Private, "Private"),
            (DropAccess::Public, "Public"),
            (
                DropAccess::Password {
                    drop_password_hash: "secret-hash".into(),
                },
                "Password",
            ),
        ] {
            let (private, hash) = access.columns();
            db.execute(
                "INSERT INTO Drops(Id,Slug,IsPrivate,DropPasswordHash,IsFavorite,FileName,FileHash,FileSizeBytes,ContentType,Location,CreatedAt)
                 VALUES(?1,?1,?2,?3,0,'a','hash',1,'text/plain','loc','2020-01-01')",
                params![label, private, hash],
            ).unwrap();
            let drop = db
                .query_row(SELECT_DROP, params![label, true], read_drop)
                .unwrap();
            assert_eq!(drop.access.columns(), (private, hash));
            let rendered = serde_json::to_value(drop).unwrap();
            assert_eq!(rendered["level"], label);
            assert!(!rendered.to_string().contains("secret-hash"));
        }
    }

    #[test]
    fn slugs_are_normalized_and_reserved_routes_stay_available() {
        assert_eq!(normalize_slug("  A-b9  "), Ok("a-b9".into()));
        for name in [
            "login", " css ", "DROPS", "api", "d", "js", "logout", "static", "upload",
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
    async fn only_page_queries_load_large_descriptions() {
        let directory = tempfile::tempdir().unwrap();
        let (store, _) = Store::open(directory.path().join("database.db"))
            .await
            .unwrap();
        store.run(|db| {
            let text = "x".repeat(1024 * 1024);
            db.execute(
                "INSERT INTO Drops(Id,Slug,Description,IsPrivate,DropPasswordHash,IsFavorite,FileName,FileHash,FileSizeBytes,ContentType,Location,CreatedAt)
                 VALUES('A','one',?,0,'secret',1,'note.txt','hash',12,'text/plain','location','2026-01-01')",
                [text],
            )?;
            Ok(())
        }).await.unwrap();
        for query in [DropQuery::Download, DropQuery::Unlock, DropQuery::Page] {
            let file = store.lookup("one".into(), query).await.unwrap().unwrap();
            assert_eq!(
                file.description.as_deref().map(str::len),
                matches!(query, DropQuery::Page).then_some(1024 * 1024)
            );
            assert_eq!(file.access.columns(), (false, Some("secret")));
            assert_eq!(file.location, "location");
        }
        let list = store.list("created_at", "desc", 1).await.unwrap();
        let expected = serde_json::json!([{
            "slug":"one", "name":"note.txt", "mime":"text/plain", "size":12,
            "created":"2026-01-01", "favorite":true, "level":"Password"
        }]);
        assert_eq!(list.count, 1);
        assert_eq!(serde_json::to_value(list.drops).unwrap(), expected);
    }

    #[tokio::test]
    async fn a_stored_upload_matches_the_committed_file() {
        let directory = tempfile::tempdir().unwrap();
        let (store, _) = Store::open(directory.path().join("database.db"))
            .await
            .unwrap();
        let mut temp = tempfile::NamedTempFile::new_in(&directory).unwrap();
        temp.write_all(b"abc").unwrap();
        let saved = store
            .insert(
                Upload {
                    temp: temp.into_temp_path(),
                    name: "메모.txt".into(),
                    mime: "text/plain".into(),
                    hash: "hash".into(),
                    size: 3,
                },
                Some(" note ".into()),
            )
            .await
            .unwrap();
        assert!(store.exists(saved.slug.clone()).await.unwrap());
        let file = store
            .lookup(saved.slug.clone(), DropQuery::Page)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(saved.slug, file.slug);
        assert_eq!(saved.name, file.name);
        assert_eq!(saved.size, file.size);
        assert_eq!(file.description.as_deref(), Some(" note "));
        assert_eq!(
            std::fs::read(directory.path().join(file.location)).unwrap(),
            b"abc"
        );
    }

    #[tokio::test]
    async fn tied_dates_keep_id_order_across_pages_in_both_directions() {
        let directory = tempfile::tempdir().unwrap();
        let (store, _) = Store::open(directory.path().join("database.db"))
            .await
            .unwrap();
        store.run(|db| {
            for n in (0..21).rev() {
                db.execute(
                    "INSERT INTO Drops(Id,Slug,IsPrivate,IsFavorite,FileName,FileHash,FileSizeBytes,ContentType,Location,CreatedAt)
                     VALUES(?1,?1,1,0,'a','hash',1,'text/plain','loc','2026-01-01')",
                    [format!("f{n:02}")],
                )?;
            }
            Ok(())
        }).await.unwrap();
        for direction in ["asc", "desc"] {
            let first = store.list("created_at", direction, 1).await.unwrap();
            let last = store.list("created_at", direction, 2).await.unwrap();
            assert_eq!(first.drops.len(), 20);
            assert_eq!(first.drops[19].slug, "f19");
            assert_eq!(last.drops.len(), 1);
            assert_eq!(last.drops[0].slug, "f20");
        }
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
}
