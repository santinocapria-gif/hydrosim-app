//! Esquema SQLite y migraciones.

use hs_core::{HsError, HsResult};
use rusqlite::{Connection, OptionalExtension};

/// Versión de esquema que escribe esta compilación.
pub const SCHEMA_VERSION: i64 = 7;

/// Migraciones: índice i lleva de la versión i a la i+1.
const MIGRATIONS: &[&str] = &[
    // 0 -> 1
    r#"
    CREATE TABLE meta (
        key   TEXT PRIMARY KEY NOT NULL,
        value TEXT NOT NULL
    );
    CREATE TABLE project_info (
        singleton    INTEGER PRIMARY KEY CHECK (singleton = 1),
        id           TEXT NOT NULL,
        name         TEXT NOT NULL,
        description  TEXT NOT NULL,
        author       TEXT NOT NULL,
        created_utc  TEXT NOT NULL,
        modified_utc TEXT NOT NULL,
        crs          TEXT
    );
    CREATE TABLE scenario (
        id          TEXT PRIMARY KEY NOT NULL,
        ord         INTEGER NOT NULL,
        name        TEXT NOT NULL,
        description TEXT NOT NULL
    );
    CREATE TABLE operation_log (
        seq       INTEGER PRIMARY KEY AUTOINCREMENT,
        time_utc  TEXT NOT NULL,
        operation TEXT NOT NULL,
        detail    TEXT NOT NULL
    );
    "#,
    // 1 -> 2 (Fase 2): capas de terreno. Metadatos como JSON versionado por
    // este mismo esquema; los rasters viven en `terrain/` dentro del paquete.
    r#"
    CREATE TABLE terrain (
        id   TEXT PRIMARY KEY NOT NULL,
        ord  INTEGER NOT NULL,
        json TEXT NOT NULL
    );
    "#,
    // 2 -> 3 (Fase 2): capas vectoriales (CAD importado y dibujo propio).
    r#"
    CREATE TABLE vector_layer (
        id   TEXT PRIMARY KEY NOT NULL,
        ord  INTEGER NOT NULL,
        json TEXT NOT NULL
    );
    "#,
    // 3 -> 4 (Fase 3): hidrología.
    r#"
    CREATE TABLE material (
        id   TEXT PRIMARY KEY NOT NULL,
        ord  INTEGER NOT NULL,
        json TEXT NOT NULL
    );
    CREATE TABLE storm (
        id   TEXT PRIMARY KEY NOT NULL,
        ord  INTEGER NOT NULL,
        json TEXT NOT NULL
    );
    CREATE TABLE subcatchment (
        id   TEXT PRIMARY KEY NOT NULL,
        ord  INTEGER NOT NULL,
        json TEXT NOT NULL
    );
    "#,
    // 4 -> 5 (Fase 4): modelos de superficie 2D.
    r#"
    CREATE TABLE surface_model (
        id   TEXT PRIMARY KEY NOT NULL,
        ord  INTEGER NOT NULL,
        json TEXT NOT NULL
    );
    "#,
    // 5 -> 6 (Fase 5): redes de drenaje.
    r#"
    CREATE TABLE network (
        id   TEXT PRIMARY KEY NOT NULL,
        ord  INTEGER NOT NULL,
        json TEXT NOT NULL
    );
    "#,
    // 6 -> 7 (Fases 8 y 9): los documentos JSON pueden traer campos y clases que
    // las versiones anteriores no entienden. Los escenarios sueltos no se usaban:
    // cada modelo 2D es uno.
    "DROP TABLE scenario;",
];

pub(crate) fn current_version(conn: &Connection) -> HsResult<i64> {
    let has_meta: bool = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name='meta'",
            [],
            |_| Ok(true),
        )
        .optional()
        .map_err(db)?
        .unwrap_or(false);
    if !has_meta {
        return Ok(0);
    }
    let v: Option<String> = conn
        .query_row(
            "SELECT value FROM meta WHERE key='schema_version'",
            [],
            |r| r.get(0),
        )
        .optional()
        .map_err(db)?;
    match v {
        None => Err(HsError::CorruptProject("falta schema_version".into())),
        Some(s) => s
            .parse()
            .map_err(|_| HsError::CorruptProject(format!("schema_version inválida: {s}"))),
    }
}

/// Lleva la base a `SCHEMA_VERSION`. Rechaza bases de una versión futura.
pub(crate) fn migrate(conn: &mut Connection) -> HsResult<()> {
    let found = current_version(conn)?;
    if found > SCHEMA_VERSION {
        return Err(HsError::UnsupportedSchema {
            found,
            supported: SCHEMA_VERSION,
        });
    }
    for v in found..SCHEMA_VERSION {
        let tx = conn.transaction().map_err(db)?;
        tx.execute_batch(MIGRATIONS[v as usize]).map_err(db)?;
        tx.execute(
            "INSERT INTO meta(key, value) VALUES('schema_version', ?1)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [(v + 1).to_string()],
        )
        .map_err(db)?;
        tx.commit().map_err(db)?;
        tracing::info!(from = v, to = v + 1, "migración de esquema aplicada");
    }
    Ok(())
}

pub(crate) fn db(e: rusqlite::Error) -> HsError {
    HsError::CorruptProject(format!("SQLite: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrations_match_version() {
        assert_eq!(MIGRATIONS.len() as i64, SCHEMA_VERSION);
    }

    #[test]
    fn fresh_db_migrates_and_is_idempotent() {
        let mut c = Connection::open_in_memory().unwrap();
        migrate(&mut c).unwrap();
        assert_eq!(current_version(&c).unwrap(), SCHEMA_VERSION);
        migrate(&mut c).unwrap();
        assert_eq!(current_version(&c).unwrap(), SCHEMA_VERSION);
    }

    #[test]
    fn migrates_v1_database_to_current() {
        let mut c = Connection::open_in_memory().unwrap();
        c.execute_batch(MIGRATIONS[0]).unwrap();
        c.execute(
            "INSERT INTO meta(key,value) VALUES('schema_version','1')",
            [],
        )
        .unwrap();
        migrate(&mut c).unwrap();
        assert_eq!(current_version(&c).unwrap(), SCHEMA_VERSION);
        c.execute("INSERT INTO terrain(id,ord,json) VALUES('a',0,'{}')", [])
            .unwrap();
        c.execute(
            "INSERT INTO vector_layer(id,ord,json) VALUES('a',0,'{}')",
            [],
        )
        .unwrap();
        for t in [
            "material",
            "storm",
            "subcatchment",
            "surface_model",
            "network",
        ] {
            c.execute(
                &format!("INSERT INTO {t}(id,ord,json) VALUES('a',0,'{{}}')"),
                [],
            )
            .unwrap();
        }
    }

    #[test]
    fn rejects_future_schema() {
        let mut c = Connection::open_in_memory().unwrap();
        migrate(&mut c).unwrap();
        c.execute("UPDATE meta SET value='999' WHERE key='schema_version'", [])
            .unwrap();
        assert!(matches!(
            migrate(&mut c),
            Err(HsError::UnsupportedSchema { found: 999, .. })
        ));
    }
}
