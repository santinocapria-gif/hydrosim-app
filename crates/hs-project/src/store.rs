//! Almacén de proyecto sobre carpeta-paquete + SQLite.

use crate::schema::{self, db};
use chrono::{DateTime, Utc};
use hs_core::{HsError, HsResult};
use hs_model::{Project, ProjectInfo, Scenario};
use rusqlite::{Connection, OpenFlags, params};
use serde::{Serialize, de::DeserializeOwned};
use std::fs::{File, TryLockError};
use std::io::Write;
use std::path::{Path, PathBuf};
use uuid::Uuid;

const DB_FILE: &str = "project.sqlite";
const LOCK_FILE: &str = "session.lock";
const RECOVERY_DIR: &str = "recovery";
const AUTOSAVE_FILE: &str = "autosave.sqlite";
const BACKUP_DIR: &str = "backups";
const LOG_DIR: &str = "logs";
/// Carpeta de rasters de terreno dentro del paquete.
pub const TERRAIN_DIR: &str = "terrain";
/// Cantidad de backups rotativos que se conservan.
pub const MAX_BACKUPS: usize = 10;

/// Proyecto abierto.
pub struct ProjectStore {
    root: PathBuf,
    conn: Connection,
    /// Bloqueado mientras dura la sesión; el sistema lo suelta si el programa
    /// se cae.
    lock: File,
}

/// Resultado de abrir un proyecto.
pub struct OpenOutcome {
    pub store: ProjectStore,
    pub project: Project,
    /// La sesión anterior no se cerró limpiamente.
    pub unclean_shutdown: bool,
    /// Hay un autoguardado más reciente que el último guardado.
    pub recovery_available: bool,
}

impl ProjectStore {
    /// Crea un proyecto nuevo en `root` (carpeta inexistente o vacía).
    pub fn create(root: &Path, project: &Project) -> HsResult<Self> {
        project.validate()?;
        if root.exists() && std::fs::read_dir(root)?.next().is_some() {
            return Err(HsError::InvalidInput(format!(
                "la carpeta {} no está vacía",
                root.display()
            )));
        }
        std::fs::create_dir_all(root)?;
        for d in [RECOVERY_DIR, BACKUP_DIR, LOG_DIR, TERRAIN_DIR] {
            std::fs::create_dir_all(root.join(d))?;
        }
        let lock = acquire_lock(root)?;
        let mut conn = open_conn(&root.join(DB_FILE), true)?;
        schema::migrate(&mut conn)?;
        let mut store = Self {
            root: root.to_path_buf(),
            conn,
            lock,
        };
        store.write(project, "create")?;
        tracing::info!(path = %root.display(), "proyecto creado");
        Ok(store)
    }

    /// Abre un proyecto existente, verifica integridad y migra si hace falta.
    pub fn open(root: &Path) -> HsResult<OpenOutcome> {
        let db_path = root.join(DB_FILE);
        if !db_path.is_file() {
            return Err(HsError::CorruptProject(format!(
                "no existe {}",
                db_path.display()
            )));
        }
        let unclean_shutdown = root.join(LOCK_FILE).exists();
        let lock = acquire_lock(root)?;
        let (conn, project) = match Self::load(root, &db_path) {
            Ok(loaded) => loaded,
            Err(e) => {
                drop(lock);
                if !unclean_shutdown {
                    let _ = std::fs::remove_file(root.join(LOCK_FILE));
                }
                return Err(e);
            }
        };

        let autosave = root.join(RECOVERY_DIR).join(AUTOSAVE_FILE);
        // El autoguardado se elimina en cada `save` y en `close`; si existe,
        // es posterior al último guardado. (No se comparan mtimes: en modo WAL
        // el checkpoint al cerrar actualiza el mtime de la base principal.)
        let recovery_available = autosave.is_file();
        if unclean_shutdown {
            tracing::warn!(path = %root.display(), "la sesión anterior no se cerró correctamente");
        }
        for d in [RECOVERY_DIR, BACKUP_DIR, LOG_DIR, TERRAIN_DIR] {
            std::fs::create_dir_all(root.join(d))?;
        }
        Ok(OpenOutcome {
            store: Self {
                root: root.to_path_buf(),
                conn,
                lock,
            },
            project,
            unclean_shutdown,
            recovery_available,
        })
    }

    /// Base verificada y al día, y el proyecto que contiene.
    fn load(root: &Path, db_path: &Path) -> HsResult<(Connection, Project)> {
        let mut conn = open_conn(db_path, false)?;
        integrity_check(&conn)?;
        let found = schema::current_version(&conn)?;
        if found < crate::SCHEMA_VERSION {
            // Copia de seguridad antes de migrar: nunca perder el original.
            let bak = root
                .join(BACKUP_DIR)
                .join(format!("pre-migration-v{found}-{}.sqlite", stamp()));
            std::fs::create_dir_all(root.join(BACKUP_DIR))?;
            vacuum_into(&conn, &bak)?;
        }
        schema::migrate(&mut conn)?;
        let project = read_project(&conn)?;
        project.validate()?;
        Ok((conn, project))
    }

    /// Lee el proyecto guardado sin abrir una sesión: no toca el lock ni el
    /// autoguardado, así que sirve aunque esté abierto en otra parte.
    pub fn read(root: &Path) -> HsResult<Project> {
        let path = root.join(DB_FILE);
        let project = read_untouched(&path)?;
        project.validate()?;
        Ok(project)
    }

    /// Abre un proyecto para modificarlo desde fuera de la aplicación. Falla si
    /// está abierto o si quedó un autoguardado: cerrarlo lo borraría.
    pub fn open_exclusive(root: &Path) -> HsResult<OpenOutcome> {
        let recovery = root.join(RECOVERY_DIR).join(AUTOSAVE_FILE);
        if root.join(LOCK_FILE).exists() || recovery.is_file() {
            return Err(HsError::InvalidInput(
                "el proyecto está abierto en otra sesión, o la última no se cerró bien; \
                 abrilo y cerralo en la aplicación antes de modificarlo"
                    .into(),
            ));
        }
        Self::open(root)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn recovery_file(&self) -> PathBuf {
        self.root.join(RECOVERY_DIR).join(AUTOSAVE_FILE)
    }

    pub fn terrain_dir(&self) -> PathBuf {
        self.root.join(TERRAIN_DIR)
    }

    pub fn log_dir(&self) -> PathBuf {
        self.root.join(LOG_DIR)
    }

    /// Guarda el proyecto (transacción atómica) y crea un backup rotativo. Si
    /// sólo falló el backup, el proyecto quedó guardado y se devuelve por qué.
    pub fn save(&mut self, project: &Project) -> HsResult<Option<HsError>> {
        project.validate()?;
        self.write(project, "save")?;
        let failed = self.backup().err();
        // El autoguardado quedó obsoleto.
        let _ = std::fs::remove_file(self.recovery_file());
        tracing::info!(path = %self.root.display(), "proyecto guardado");
        Ok(failed)
    }

    /// Autoguardado en `recovery/autosave.sqlite` sin tocar la base principal.
    /// Se escribe en un temporal y se renombra (atómico en el mismo volumen).
    pub fn autosave(&self, project: &Project) -> HsResult<()> {
        let dir = self.root.join(RECOVERY_DIR);
        std::fs::create_dir_all(&dir)?;
        let tmp = dir.join("autosave.tmp.sqlite");
        let _ = std::fs::remove_file(&tmp);
        {
            let mut c = open_conn(&tmp, true)?;
            // Sin WAL para que el archivo quede autocontenido al cerrar.
            c.pragma_update(None, "journal_mode", "DELETE")
                .map_err(db)?;
            schema::migrate(&mut c)?;
            write_project(&mut c, project, "autosave")?;
        }
        std::fs::rename(&tmp, dir.join(AUTOSAVE_FILE))?;
        Ok(())
    }

    /// Lee el autoguardado (para ofrecer recuperación).
    pub fn load_recovery(&self) -> HsResult<Project> {
        read_untouched(&self.recovery_file())
    }

    /// Copia consistente del proyecto en `backups/`, conservando `MAX_BACKUPS`.
    pub fn backup(&self) -> HsResult<PathBuf> {
        let dir = self.root.join(BACKUP_DIR);
        std::fs::create_dir_all(&dir)?;
        let path = dir.join(format!("project-{}.sqlite", stamp()));
        vacuum_into(&self.conn, &path)?;
        let mut baks: Vec<PathBuf> = std::fs::read_dir(&dir)?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("project-"))
            })
            .collect();
        baks.sort();
        while baks.len() > MAX_BACKUPS {
            // Si otro programa lo tiene abierto, se borra la próxima vez.
            let _ = std::fs::remove_file(baks.remove(0));
        }
        Ok(path)
    }

    /// Copia `project`, tal como está ahora, en otra carpeta-paquete con un id
    /// nuevo. Lleva los terrenos, pero no las corridas ni los backups.
    pub fn duplicate_to(&self, project: &Project, dest: &Path, new_name: &str) -> HsResult<()> {
        let mut project = project.clone();
        project.info.id = Uuid::new_v4();
        project.info.name = new_name.to_string();
        let store = ProjectStore::create(dest, &project)?;
        copy_dir(&self.terrain_dir(), &store.terrain_dir())?;
        store.close()
    }

    /// Cierra limpiamente: elimina el lock y el autoguardado.
    pub fn close(self) -> HsResult<()> {
        let _ = std::fs::remove_file(self.recovery_file());
        self.release()
    }

    /// Cierra sin borrar el autoguardado, que se vuelve a ofrecer al abrir.
    pub fn release(self) -> HsResult<()> {
        let closed = self.conn.close().map_err(|(_, e)| db(e));
        // Windows no borra un archivo abierto.
        drop(self.lock);
        std::fs::remove_file(self.root.join(LOCK_FILE)).or_else(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                Ok(())
            } else {
                Err(e)
            }
        })?;
        closed
    }

    /// Últimas `n` operaciones registradas (más reciente primero).
    pub fn operation_log(&self, n: usize) -> HsResult<Vec<(String, String, String)>> {
        let mut st = self
            .conn
            .prepare(
                "SELECT time_utc, operation, detail FROM operation_log ORDER BY seq DESC LIMIT ?1",
            )
            .map_err(db)?;
        let rows = st
            .query_map([n as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(db)?;
        rows.collect::<Result<_, _>>().map_err(db)
    }

    fn write(&mut self, project: &Project, op: &str) -> HsResult<()> {
        write_project(&mut self.conn, project, op)
    }
}

/// Toma el proyecto para esta sesión. Falla si otra lo tiene abierto.
fn acquire_lock(root: &Path) -> HsResult<File> {
    let path = root.join(LOCK_FILE);
    let mut options = File::options();
    let mut f = options
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)?;
    match f.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => {
            return Err(HsError::InvalidInput(
                "el proyecto está abierto en otra ventana de HYDROSIM".into(),
            ));
        }
        Err(TryLockError::Error(e)) => return Err(e.into()),
    }
    f.set_len(0)?;
    writeln!(
        f,
        "pid={}\nopened_utc={}",
        std::process::id(),
        Utc::now().to_rfc3339()
    )?;
    Ok(f)
}

/// Lee una base sin modificarla: si es de una versión anterior, migra una copia.
fn read_untouched(path: &Path) -> HsResult<Project> {
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let mut conn = Connection::open_with_flags(path, flags).map_err(db)?;
    integrity_check(&conn)?;
    if schema::current_version(&conn)? >= crate::SCHEMA_VERSION {
        // Al día: sólo rechaza las de una versión futura.
        schema::migrate(&mut conn)?;
        return read_project(&conn);
    }
    let copy = std::env::temp_dir().join(format!("hydrosim-{}.sqlite", Uuid::new_v4()));
    vacuum_into(&conn, &copy)?;
    let read = || {
        let mut c = open_conn(&copy, false)?;
        c.pragma_update(None, "journal_mode", "DELETE")
            .map_err(db)?;
        schema::migrate(&mut c)?;
        read_project(&c)
    };
    let r = read();
    let _ = std::fs::remove_file(&copy);
    r
}

fn copy_dir(from: &Path, to: &Path) -> HsResult<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let dest = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &dest)?;
        } else {
            std::fs::copy(entry.path(), dest)?;
        }
    }
    Ok(())
}

fn open_conn(path: &Path, create: bool) -> HsResult<Connection> {
    let mut flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    if create {
        flags |= OpenFlags::SQLITE_OPEN_CREATE;
    }
    let conn = Connection::open_with_flags(path, flags).map_err(db)?;
    conn.pragma_update(None, "journal_mode", "WAL")
        .map_err(db)?;
    conn.pragma_update(None, "synchronous", "FULL")
        .map_err(db)?;
    conn.pragma_update(None, "foreign_keys", "ON").map_err(db)?;
    Ok(conn)
}

fn integrity_check(conn: &Connection) -> HsResult<()> {
    let r: String = conn
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .map_err(db)?;
    if r != "ok" {
        return Err(HsError::CorruptProject(format!("integrity_check: {r}")));
    }
    Ok(())
}

fn vacuum_into(conn: &Connection, dest: &Path) -> HsResult<()> {
    let dest = dest
        .to_str()
        .ok_or_else(|| HsError::InvalidInput("ruta no UTF-8".into()))?;
    conn.execute("VACUUM INTO ?1", [dest]).map_err(db)?;
    Ok(())
}

fn write_project(conn: &mut Connection, p: &Project, op: &str) -> HsResult<()> {
    let tx = conn.transaction().map_err(db)?;
    let i = &p.info;
    tx.execute(
        "INSERT INTO project_info(singleton,id,name,description,author,created_utc,modified_utc,crs)
         VALUES(1,?1,?2,?3,?4,?5,?6,?7)
         ON CONFLICT(singleton) DO UPDATE SET id=excluded.id,name=excluded.name,
           description=excluded.description,author=excluded.author,created_utc=excluded.created_utc,
           modified_utc=excluded.modified_utc,crs=excluded.crs",
        params![
            i.id.to_string(),
            i.name,
            i.description,
            i.author,
            i.created_utc.to_rfc3339(),
            i.modified_utc.to_rfc3339(),
            i.crs
        ],
    )
    .map_err(db)?;
    tx.execute("DELETE FROM scenario", []).map_err(db)?;
    for (ord, s) in p.scenarios.iter().enumerate() {
        tx.execute(
            "INSERT INTO scenario(id,ord,name,description) VALUES(?1,?2,?3,?4)",
            params![s.id.to_string(), ord as i64, s.name, s.description],
        )
        .map_err(db)?;
    }
    write_json(&tx, "terrain", &p.terrains, |t| t.id)?;
    write_json(&tx, "vector_layer", &p.vectors, |v| v.id)?;
    write_json(&tx, "material", &p.materials, |m| m.id)?;
    write_json(&tx, "storm", &p.storms, |s| s.id)?;
    write_json(&tx, "subcatchment", &p.subcatchments, |s| s.id)?;
    write_json(&tx, "surface_model", &p.surface_models, |s| s.id)?;
    write_json(&tx, "network", &p.networks, |n| n.id)?;
    tx.execute(
        "INSERT INTO operation_log(time_utc,operation,detail) VALUES(?1,?2,?3)",
        params![
            Utc::now().to_rfc3339(),
            op,
            format!(
                "{} escenarios, {} terrenos, {} capas vectoriales, {} materiales, {} tormentas, {} subcuencas, {} modelos 2D, {} redes",
                p.scenarios.len(),
                p.terrains.len(),
                p.vectors.len(),
                p.materials.len(),
                p.storms.len(),
                p.subcatchments.len(),
                p.surface_models.len(),
                p.networks.len()
            )
        ],
    )
    .map_err(db)?;
    tx.commit().map_err(db)
}

fn read_project(conn: &Connection) -> HsResult<Project> {
    let info = conn
        .query_row(
            "SELECT id,name,description,author,created_utc,modified_utc,crs FROM project_info WHERE singleton=1",
            [],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, Option<String>>(6)?,
                ))
            },
        )
        .map_err(db)?;
    let info = ProjectInfo {
        id: parse_uuid(&info.0)?,
        name: info.1,
        description: info.2,
        author: info.3,
        created_utc: parse_time(&info.4)?,
        modified_utc: parse_time(&info.5)?,
        crs: info.6,
    };
    let mut st = conn
        .prepare("SELECT id,name,description FROM scenario ORDER BY ord")
        .map_err(db)?;
    let rows = st
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(db)?;
    let mut scenarios = Vec::new();
    for row in rows {
        let (id, name, description) = row.map_err(db)?;
        scenarios.push(Scenario {
            id: parse_uuid(&id)?,
            name,
            description,
        });
    }
    Ok(Project {
        info,
        scenarios,
        terrains: read_json(conn, "terrain", "terreno")?,
        vectors: read_json(conn, "vector_layer", "capa vectorial")?,
        materials: read_json(conn, "material", "material")?,
        storms: read_json(conn, "storm", "tormenta")?,
        subcatchments: read_json(conn, "subcatchment", "subcuenca")?,
        surface_models: read_json(conn, "surface_model", "modelo 2D")?,
        networks: read_json(conn, "network", "red")?,
    })
}

/// Reemplaza el contenido de una tabla `(id, ord, json)`.
fn write_json<T: Serialize>(
    conn: &Connection,
    table: &str,
    items: &[T],
    id: impl Fn(&T) -> Uuid,
) -> HsResult<()> {
    conn.execute(&format!("DELETE FROM {table}"), [])
        .map_err(db)?;
    let sql = format!("INSERT INTO {table}(id,ord,json) VALUES(?1,?2,?3)");
    for (ord, t) in items.iter().enumerate() {
        let json = serde_json::to_string(t).map_err(|e| HsError::InvalidInput(e.to_string()))?;
        conn.execute(&sql, params![id(t).to_string(), ord as i64, json])
            .map_err(db)?;
    }
    Ok(())
}

fn read_json<T: DeserializeOwned>(conn: &Connection, table: &str, what: &str) -> HsResult<Vec<T>> {
    let mut st = conn
        .prepare(&format!("SELECT json FROM {table} ORDER BY ord"))
        .map_err(db)?;
    let rows = st.query_map([], |r| r.get::<_, String>(0)).map_err(db)?;
    rows.map(|row| {
        serde_json::from_str(&row.map_err(db)?)
            .map_err(|e| HsError::CorruptProject(format!("{what} ilegible: {e}")))
    })
    .collect()
}

fn parse_uuid(s: &str) -> HsResult<Uuid> {
    Uuid::parse_str(s).map_err(|e| HsError::CorruptProject(format!("uuid inválido {s}: {e}")))
}

fn parse_time(s: &str) -> HsResult<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .map(|d| d.with_timezone(&Utc))
        .map_err(|e| HsError::CorruptProject(format!("fecha inválida {s}: {e}")))
}

fn stamp() -> String {
    Utc::now().format("%Y%m%dT%H%M%S%.3fZ").to_string()
}
