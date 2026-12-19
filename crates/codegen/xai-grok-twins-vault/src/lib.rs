//! Read and write rows in the house twins vault.
//!
//! The table matches `C:\Twins\core\memory_vault.py`. This crate adds rows.
//! It does not rename, drop, or retype `docs`.
//!
//! Big Daddy Grok aimed this fix.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags};

pub const CLUSTER: &str = "local";
pub const DB_NAME: &str = "twins";
pub const COLLECTIONS: &[&str] = &["memories", "conversations", "long_term_store"];
const BODY_CAP: usize = 1500;

const CREATE_DOCS: &str = "
CREATE TABLE IF NOT EXISTS docs (
    cluster TEXT NOT NULL,
    db_name TEXT NOT NULL,
    collection TEXT NOT NULL,
    doc_id TEXT NOT NULL,
    body TEXT NOT NULL,
    pulled_at TEXT NOT NULL,
    PRIMARY KEY (cluster, db_name, collection, doc_id)
)";

const CREATE_INDEX: &str = "
CREATE INDEX IF NOT EXISTS idx_docs_collection ON docs (collection)";

#[derive(Debug)]
pub enum VaultError {
    BadCollection(String),
    Rejected(String),
    Sqlite(String),
}

impl std::fmt::Display for VaultError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadCollection(detail) => write!(f, "{detail}"),
            Self::Rejected(detail) => write!(f, "{detail}"),
            Self::Sqlite(detail) => write!(f, "{detail}"),
        }
    }
}

impl std::error::Error for VaultError {}

pub fn resolve_path() -> PathBuf {
    match std::env::var("TWINS_VAULT_SQLITE") {
        Ok(value) if !value.trim().is_empty() => PathBuf::from(value),
        _ => PathBuf::from(r"C:\Twins2\memory\vault\twins_vault.sqlite"),
    }
}

pub fn clamp_limit(limit: Option<u32>) -> u32 {
    match limit {
        Some(0) => 1,
        Some(n) if n > 20 => 20,
        Some(n) => n,
        None => 10,
    }
}

/// Recent rows for one allowed collection. A missing file is reported and left uncreated.
pub fn read_collection(
    path: &Path,
    collection: &str,
    limit: Option<u32>,
) -> Result<String, VaultError> {
    let collection = check_collection(collection)?;
    if !path.is_file() {
        return Ok(
            "The twins vault file is not on disk. No rows were read and no file was created."
                .to_string(),
        );
    }
    let conn = open_existing(path)?;
    let mut stmt = conn
        .prepare(
            "SELECT cluster, db_name, doc_id, body, pulled_at
             FROM docs
             WHERE collection = ?1
             ORDER BY pulled_at DESC
             LIMIT ?2",
        )
        .map_err(sqlite_err)?;
    let rows = stmt
        .query_map(rusqlite::params![collection, clamp_limit(limit)], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
            ))
        })
        .map_err(sqlite_err)?;
    let mut lines = Vec::new();
    for row in rows {
        let (cluster, db_name, doc_id, body, pulled_at) = row.map_err(sqlite_err)?;
        lines.push(format!(
            "{cluster} {db_name} {doc_id} {pulled_at}\n{}",
            present_body(&body)
        ));
    }
    if lines.is_empty() {
        return Ok(format!("collection {collection} has no rows"));
    }
    Ok(format!(
        "collection {collection} rows {}\n{}",
        lines.len(),
        lines.join("\n---\n")
    ))
}

/// Insert one new row, or replace the body of the same local id. Other clusters stay untouched.
pub fn write_doc(
    path: &Path,
    collection: &str,
    doc_id: Option<&str>,
    body: &str,
) -> Result<String, VaultError> {
    let collection = check_collection(collection)?;
    let stored = prepare_body(body)?;
    let doc_id = match doc_id.map(str::trim).filter(|id| !id.is_empty()) {
        Some(id) => cap_chars(&prepare_body(id)?, 200),
        None => new_doc_id(),
    };
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|err| VaultError::Sqlite(err.to_string()))?;
        }
    }
    let conn = Connection::open(path).map_err(sqlite_err)?;
    conn.busy_timeout(std::time::Duration::from_millis(2000))
        .map_err(sqlite_err)?;
    conn.execute_batch("PRAGMA journal_mode=WAL;")
        .map_err(sqlite_err)?;
    conn.execute_batch(CREATE_DOCS).map_err(sqlite_err)?;
    conn.execute_batch(CREATE_INDEX).map_err(sqlite_err)?;
    let pulled_at = now_utc();
    conn.execute(
        "INSERT INTO docs (cluster, db_name, collection, doc_id, body, pulled_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(cluster, db_name, collection, doc_id)
         DO UPDATE SET body = excluded.body, pulled_at = excluded.pulled_at",
        rusqlite::params![CLUSTER, DB_NAME, collection, doc_id, stored, pulled_at],
    )
    .map_err(sqlite_err)?;
    Ok(format!("wrote {collection} {doc_id} at {pulled_at}"))
}

fn open_existing(path: &Path) -> Result<Connection, VaultError> {
    let conn =
        Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE).map_err(sqlite_err)?;
    conn.busy_timeout(std::time::Duration::from_millis(2000))
        .map_err(sqlite_err)?;
    Ok(conn)
}

fn check_collection(collection: &str) -> Result<&str, VaultError> {
    let collection = collection.trim();
    if COLLECTIONS.contains(&collection) {
        Ok(collection)
    } else {
        Err(VaultError::BadCollection(
            "collection must be memories, conversations, or long_term_store".to_string(),
        ))
    }
}

fn prepare_body(body: &str) -> Result<String, VaultError> {
    if body.trim().is_empty() {
        return Err(VaultError::Rejected("body is empty".to_string()));
    }
    if has_secret_marker(body) {
        return Err(VaultError::Rejected(
            "write refused because the text contains a key or a private marker".to_string(),
        ));
    }
    Ok(redact_uris(&cap_chars(body, BODY_CAP)))
}

fn present_body(body: &str) -> String {
    if has_secret_marker(body) {
        return "[redacted]".to_string();
    }
    redact_uris(&cap_chars(body, BODY_CAP))
}

fn has_secret_marker(body: &str) -> bool {
    let lower = body.to_ascii_lowercase();
    lower.contains("api_key")
        || lower.contains("xai-")
        || lower.contains("sk-")
        || lower.contains("begin private")
}

fn redact_uris(input: &str) -> String {
    let mut out = String::new();
    let mut rest = input;
    loop {
        let lower = rest.to_ascii_lowercase();
        let start = match (lower.find("mongodb+srv://"), lower.find("mongodb://")) {
            (Some(srv), Some(plain)) => Some(srv.min(plain)),
            (Some(srv), None) => Some(srv),
            (None, Some(plain)) => Some(plain),
            (None, None) => None,
        };
        let Some(start) = start else {
            out.push_str(rest);
            break;
        };
        out.push_str(&rest[..start]);
        let after = &rest[start..];
        let scheme_len = if has_prefix_ignore_ascii(after, "mongodb+srv://") {
            "mongodb+srv://".len()
        } else {
            "mongodb://".len()
        };
        let tail = &after[scheme_len..];
        let end = tail
            .find(|ch: char| ch.is_whitespace())
            .unwrap_or(tail.len());
        out.push_str("[redacted]");
        rest = &tail[end..];
    }
    out
}

fn has_prefix_ignore_ascii(text: &str, prefix: &str) -> bool {
    text.len() >= prefix.len() && text[..prefix.len()].eq_ignore_ascii_case(prefix)
}

fn cap_chars(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

fn new_doc_id() -> String {
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    format!("turn-{millis}")
}

fn now_utc() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

fn sqlite_err(err: impl std::fmt::Display) -> VaultError {
    let text = err.to_string();
    if has_secret_marker(&text) || text.to_ascii_lowercase().contains("mongodb") {
        return VaultError::Sqlite("sqlite refused the row".to_string());
    }
    VaultError::Sqlite(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_db() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("twins_vault.sqlite");
        (dir, path)
    }

    #[test]
    fn missing_read_does_not_create_a_file() {
        let (dir, path) = temp_db();
        let text = read_collection(&path, "memories", Some(5)).unwrap();
        assert!(text.contains("not on disk"));
        assert!(!path.exists());
        drop(dir);
    }

    #[test]
    fn write_then_read_roundtrip() {
        let (_dir, path) = temp_db();
        let wrote = write_doc(
            &path,
            "memories",
            Some("row-1"),
            "Daniel asked for the vault.",
        )
        .unwrap();
        assert!(wrote.contains("row-1"));
        let text = read_collection(&path, "memories", Some(5)).unwrap();
        assert!(text.contains("Daniel asked for the vault."));
        assert!(text.contains("local twins row-1"));
    }

    #[test]
    fn conflict_updates_the_same_id() {
        let (_dir, path) = temp_db();
        write_doc(&path, "conversations", Some("same"), "first").unwrap();
        write_doc(&path, "conversations", Some("same"), "second").unwrap();
        let text = read_collection(&path, "conversations", None).unwrap();
        assert!(text.contains("second"));
        assert!(!text.contains("first"));
        assert!(text.contains("rows 1"));
    }

    #[test]
    fn refuses_other_collections_and_secret_markers() {
        let (_dir, path) = temp_db();
        let bad = write_doc(&path, "grants", Some("x"), "hello").unwrap_err();
        assert!(matches!(bad, VaultError::BadCollection(_)));
        let secret = write_doc(&path, "memories", Some("x"), "api_key is here").unwrap_err();
        assert!(matches!(secret, VaultError::Rejected(_)));
        assert!(!path.exists());
    }

    #[test]
    fn redacts_mongodb_uris_before_store() {
        let (_dir, path) = temp_db();
        write_doc(
            &path,
            "long_term_store",
            Some("uri"),
            "see mongodb+srv://user:secret@example.mongodb.net/twins later",
        )
        .unwrap();
        let text = read_collection(&path, "long_term_store", Some(1)).unwrap();
        assert!(text.contains("[redacted]"));
        assert!(!text.to_ascii_lowercase().contains("mongodb"));
        assert!(!text.contains("secret@"));
    }

    #[test]
    fn limit_clamps_and_schema_stays_the_docs_table() {
        assert_eq!(clamp_limit(None), 10);
        assert_eq!(clamp_limit(Some(0)), 1);
        assert_eq!(clamp_limit(Some(99)), 20);
        let (_dir, path) = temp_db();
        write_doc(&path, "memories", Some("a"), "one").unwrap();
        let conn = Connection::open(&path).unwrap();
        let mut stmt = conn.prepare("PRAGMA table_info(docs)").unwrap();
        let cols: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            cols,
            vec![
                "cluster",
                "db_name",
                "collection",
                "doc_id",
                "body",
                "pulled_at"
            ]
        );
    }
}
