use refiners_core::{Grid, History, ProtectionMapping};
use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

pub const STORAGE_FORMAT_VERSION: u32 = 1;
pub const STORAGE_ENGINE_VERSION: &str = "2.0.1";
#[cfg(feature = "duckdb-native")]
const LOCAL_ASYNC_THREADS: usize = 2;
#[cfg(feature = "duckdb-native")]
const LOCAL_READ_AHEAD_DEPTH: i64 = 0;

#[derive(Clone, Debug)]
pub(crate) struct Project {
    pub grid: Grid,
    pub history: History,
    pub protection_mapping: Option<ProtectionMapping>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StorageStatus {
    pub persistent: bool,
    pub engine_version: Option<String>,
    pub file_bytes: Option<u64>,
    pub modified_unix_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorageError {
    message: String,
}

impl StorageError {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for StorageError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for StorageError {}

#[derive(Clone, Default)]
pub struct ProjectStorage {
    directory: Option<Arc<PathBuf>>,
    lock: Arc<Mutex<()>>,
    sync_saves: bool,
}

impl ProjectStorage {
    pub fn ephemeral() -> Self {
        Self::default()
    }

    pub fn open(directory: PathBuf) -> Result<Self, StorageError> {
        #[cfg(feature = "duckdb-native")]
        {
            create_private_directory(&directory)?;
            if !directory.is_dir() {
                return Err(StorageError::new(format!(
                    "data path {} is not a directory",
                    directory.display()
                )));
            }
            restrict_directory(&directory)?;
            Ok(Self {
                directory: Some(Arc::new(directory)),
                lock: Arc::new(Mutex::new(())),
                sync_saves: false,
            })
        }
        #[cfg(not(feature = "duckdb-native"))]
        {
            let _ = directory;
            Err(StorageError::new(
                "persistent storage requires the duckdb-native feature",
            ))
        }
    }

    pub fn with_sync_saves(mut self, sync: bool) -> Self {
        self.sync_saves = sync;
        self
    }

    pub fn set_sync_saves(&mut self, sync: bool) {
        self.sync_saves = sync;
    }

    pub fn sync_saves(&self) -> bool {
        self.sync_saves
    }

    pub fn is_persistent(&self) -> bool {
        self.directory.is_some()
    }

    pub(crate) fn validate_name(&self, name: &str) -> Result<(), StorageError> {
        if self.directory.is_none() {
            return Ok(());
        }
        let normalized = refiners_web::projects::validate_project_name(name)
            .map_err(StorageError::new)?;
        if normalized != name {
            return Err(StorageError::new("project name is not normalized"));
        }
        Ok(())
    }

    pub(crate) fn load_all(&self) -> Result<BTreeMap<String, Project>, StorageError> {
        let Some(directory) = &self.directory else {
            return Ok(BTreeMap::new());
        };
        let _guard = self.lock();
        load_all_persistent(directory)
    }

    #[cfg(all(test, feature = "duckdb-native"))]
    pub(crate) fn load(&self, name: &str) -> Result<Project, StorageError> {
        let path = self.project_path(name)?;
        let _guard = self.lock();
        load_persistent(&path)
    }

    pub(crate) fn save(&self, name: &str, project: &Project) -> Result<(), StorageError> {
        let Some(_) = &self.directory else {
            return Ok(());
        };
        let path = self.project_path(name)?;
        let _guard = self.lock();
        save_persistent(&path, project)
    }

    /// Saves `project` only if `should_save()` returns `true` while holding the storage lock,
    /// preventing stale flushes from resurrecting deleted or superseded entries.
    pub(crate) fn save_if(
        &self,
        name: &str,
        project: &Project,
        should_save: impl FnOnce() -> bool,
    ) -> Result<bool, StorageError> {
        let Some(_) = &self.directory else {
            return Ok(false);
        };
        let path = self.project_path(name)?;
        let _guard = self.lock();
        if !should_save() {
            return Ok(false);
        }
        save_persistent(&path, project)?;
        Ok(true)
    }

    pub fn delete(&self, name: &str) -> Result<(), StorageError> {
        self.delete_after(name, || {})
    }

    /// Runs `before_delete` and removes the persisted file under the same storage lock.
    pub(crate) fn delete_after(
        &self,
        name: &str,
        before_delete: impl FnOnce(),
    ) -> Result<(), StorageError> {
        let Some(_) = &self.directory else {
            before_delete();
            return Ok(());
        };
        let path = self.project_path(name)?;
        let _guard = self.lock();
        before_delete();
        delete_persistent(&path)
    }

    pub fn status(&self, name: &str) -> Result<StorageStatus, StorageError> {
        let Some(_) = &self.directory else {
            return Ok(StorageStatus::default());
        };
        let path = self.project_path(name)?;
        let _guard = self.lock();
        status_persistent(&path)
    }

    #[cfg(all(test, feature = "duckdb-native"))]
    pub(crate) fn query(&self, name: &str, sql: &str) -> Result<Grid, StorageError> {
        let path = self.project_path(name)?;
        let _guard = self.lock();
        query_persistent(&path, sql)
    }

    fn lock(&self) -> MutexGuard<'_, ()> {
        self.lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn project_path(&self, name: &str) -> Result<PathBuf, StorageError> {
        let directory = self.directory.as_ref().ok_or_else(|| {
            StorageError::new("project storage is ephemeral; no database file exists")
        })?;
        let normalized = refiners_web::projects::validate_project_name(name)
            .map_err(StorageError::new)?;
        if normalized != name {
            return Err(StorageError::new("project name is not normalized"));
        }
        Ok(directory.join(format!("{name}.duckdb")))
    }
}

#[cfg(feature = "duckdb-native")]
fn load_all_persistent(
    directory: &Path,
) -> Result<BTreeMap<String, Project>, StorageError> {
    let mut projects = BTreeMap::new();
    let entries = std::fs::read_dir(directory).map_err(|error| {
        StorageError::new(format!(
            "could not read data directory {}: {error}",
            directory.display()
        ))
    })?;
    for entry in entries {
        let entry = entry.map_err(|error| StorageError::new(error.to_string()))?;
        let file_name = entry.file_name().into_string().map_err(|_| {
            StorageError::new("data directory contains a non-UTF-8 file name")
        })?;
        let Some(name) = file_name.strip_suffix(".duckdb") else {
            continue;
        };
        if !entry
            .file_type()
            .map_err(|error| StorageError::new(error.to_string()))?
            .is_file()
        {
            return Err(StorageError::new(format!(
                "project path {file_name:?} is not a file"
            )));
        }
        let normalized = refiners_web::projects::validate_project_name(name)
            .map_err(StorageError::new)?;
        if normalized != name {
            return Err(StorageError::new(format!(
                "project file {file_name:?} has a non-normalized name"
            )));
        }
        let project = load_persistent(&entry.path())?;
        projects.insert(name.to_string(), project);
    }
    Ok(projects)
}

#[cfg(not(feature = "duckdb-native"))]
fn load_all_persistent(_directory: &Path) -> Result<BTreeMap<String, Project>, StorageError> {
    Err(StorageError::new(
        "persistent storage requires the duckdb-native feature",
    ))
}

#[cfg(feature = "duckdb-native")]
fn save_persistent(path: &Path, project: &Project) -> Result<(), StorageError> {
    use refiners_core::importer::MAX_IMPORT_BYTES;
    use refiners_core::DuckDbBridge;
    use refiners_export::archive_exporter::history_to_json;
    use refiners_web::grid_to_dto;

    validate_grid_for_storage(&project.grid)?;
    let grid_json = serde_json::to_string(&grid_to_dto(&project.grid))
        .map_err(|error| StorageError::new(format!("grid serialization failed: {error}")))?;
    let history_json = serde_json::to_string(&history_to_json(&project.history))
        .map_err(|error| StorageError::new(format!("history serialization failed: {error}")))?;
    for (label, json) in [
        ("grid", grid_json.as_str()),
        ("history", history_json.as_str()),
    ] {
        if json.len() > MAX_IMPORT_BYTES {
            return Err(StorageError::new(format!(
                "{label} exceeds the {MAX_IMPORT_BYTES}-byte persistence cap"
            )));
        }
    }

    reject_symlink(path)?;
    let wal = wal_path(path);
    reject_symlink(&wal)?;
    let existed = std::fs::symlink_metadata(path).is_ok();
    let result = (|| {
        let mut bridge = DuckDbBridge::open_tuned(path, LOCAL_ASYNC_THREADS, LOCAL_READ_AHEAD_DEPTH)
            .map_err(|error| StorageError::new(error.to_string()))?;
        bridge
            .execute("BEGIN TRANSACTION")
            .map_err(|error| StorageError::new(error.to_string()))?;
        let transaction = (|| {
            bridge
                .execute(
                    "CREATE TABLE IF NOT EXISTS refiners_meta (key VARCHAR PRIMARY KEY, value VARCHAR NOT NULL)",
                )
                .map_err(|error| StorageError::new(error.to_string()))?;
            bridge
                .execute("DELETE FROM refiners_meta")
                .map_err(|error| StorageError::new(error.to_string()))?;
            let format_version = STORAGE_FORMAT_VERSION.to_string();
            for (key, value) in [
                ("format_version", format_version.as_str()),
                ("engine_version", STORAGE_ENGINE_VERSION),
                ("grid_json", grid_json.as_str()),
                ("history_json", history_json.as_str()),
            ] {
                put_meta(&bridge, key, value)?;
            }
            bridge
                .load_grid(&project.grid, "refine_grid")
                .map_err(|error| StorageError::new(error.to_string()))?;
            bridge
                .execute("COMMIT")
                .map_err(|error| StorageError::new(error.to_string()))?;
            bridge
                .execute("CHECKPOINT")
                .map_err(|error| StorageError::new(error.to_string()))?;
            Ok(())
        })();
        if transaction.is_err() {
            let _ = bridge.execute("ROLLBACK");
        }
        transaction
    })();
    if result.is_err() && !existed {
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_file(wal_path(path));
    }
    result?;
    restrict_file(path)?;
    if std::fs::symlink_metadata(&wal).is_ok() {
        restrict_file(&wal)?;
    }
    Ok(())
}

#[cfg(not(feature = "duckdb-native"))]
fn save_persistent(_path: &Path, _project: &Project) -> Result<(), StorageError> {
    Err(StorageError::new(
        "persistent storage requires the duckdb-native feature",
    ))
}

#[cfg(feature = "duckdb-native")]
fn put_meta(
    bridge: &refiners_core::DuckDbBridge,
    key: &str,
    value: &str,
) -> Result<(), StorageError> {
    let mut statement = bridge
        .connection()
        .prepare("INSERT INTO refiners_meta (key, value) VALUES (?1, ?2)")
        .map_err(|error| StorageError::new(error.to_string()))?;
    statement
        .execute([key, value])
        .map_err(|error| StorageError::new(error.to_string()))?;
    Ok(())
}

#[cfg(feature = "duckdb-native")]
fn load_persistent(path: &Path) -> Result<Project, StorageError> {
    use refiners_core::{
        parse_project_history_json, restore_project_history, CellValue, DuckDbBridge,
    };
    use refiners_web::{grid_from_dto, GridDto};

    reject_symlink(path)?;
    reject_symlink(&wal_path(path))?;
    if !path.is_file() {
        return Err(StorageError::new(format!(
            "project database {} does not exist",
            path.display()
        )));
    }
    let bridge = DuckDbBridge::open_tuned(path, LOCAL_ASYNC_THREADS, LOCAL_READ_AHEAD_DEPTH)
        .map_err(|error| StorageError::new(error.to_string()))?;
    let meta = read_meta(&bridge)?;
    let format_version = required_meta(&meta, "format_version")?
        .parse::<u32>()
        .map_err(|_| StorageError::new("invalid storage format version"))?;
    if format_version != STORAGE_FORMAT_VERSION {
        return Err(StorageError::new(format!(
            "unsupported storage format {format_version}; expected {STORAGE_FORMAT_VERSION}"
        )));
    }
    let engine_version = required_meta(&meta, "engine_version")?;
    if engine_version != STORAGE_ENGINE_VERSION {
        return Err(StorageError::new(format!(
            "project was written by DuckDB {engine_version}; this server requires {STORAGE_ENGINE_VERSION}"
        )));
    }
    let grid_json = required_meta(&meta, "grid_json")?;
    let dto: GridDto = serde_json::from_str(grid_json)
        .map_err(|error| StorageError::new(format!("invalid persisted grid JSON: {error}")))?;
    let grid = grid_from_dto(&dto).map_err(StorageError::new)?;
    let history_json = required_meta(&meta, "history_json")?;
    let log = parse_project_history_json(history_json, &grid)
        .map_err(|error| StorageError::new(format!("invalid persisted history: {error}")))?;
    let history = restore_project_history(&grid, &log)
        .map_err(|error| StorageError::new(format!("could not restore persisted history: {error}")))?;
    // Pseudonym mappings remain strictly in memory and are not loaded from disk.
    let protection_mapping = None;
    let count = bridge
        .query("SELECT CAST(COUNT(*) AS DOUBLE) AS refine_count FROM refine_grid")
        .map_err(|error| StorageError::new(format!("invalid analytical table: {error}")))?;
    let stored_rows = count
        .row(0)
        .ok()
        .and_then(|row| row.get(0))
        .and_then(|cell| match cell.value() {
            CellValue::Number(number) if *number >= 0.0 => Some(*number as usize),
            value => value.to_string().parse::<usize>().ok(),
        })
        .ok_or_else(|| {
            StorageError::new(format!(
                "analytical table returned an invalid row count: {count:?}"
            ))
        })?;
    if stored_rows != grid.len() {
        return Err(StorageError::new(format!(
            "analytical table has {stored_rows} rows but persisted grid has {}",
            grid.len()
        )));
    }
    Ok(Project {
        grid,
        history,
        protection_mapping,
    })
}


#[cfg(feature = "duckdb-native")]
fn read_meta(
    bridge: &refiners_core::DuckDbBridge,
) -> Result<BTreeMap<String, String>, StorageError> {
    let mut statement = bridge
        .connection()
        .prepare("SELECT key, value FROM refiners_meta")
        .map_err(|error| StorageError::new(format!("could not read project metadata: {error}")))?;
    let rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|error| StorageError::new(error.to_string()))?;
    let mut meta = BTreeMap::new();
    for row in rows {
        let (key, value) = row.map_err(|error| StorageError::new(error.to_string()))?;
        if meta.insert(key.clone(), value).is_some() {
            return Err(StorageError::new(format!(
                "duplicate project metadata key {key:?}"
            )));
        }
    }
    Ok(meta)
}

#[cfg(feature = "duckdb-native")]
fn required_meta<'a>(
    meta: &'a BTreeMap<String, String>,
    key: &str,
) -> Result<&'a str, StorageError> {
    meta.get(key)
        .map(String::as_str)
        .ok_or_else(|| StorageError::new(format!("missing project metadata key {key:?}")))
}

#[cfg(feature = "duckdb-native")]
fn validate_grid_for_storage(grid: &Grid) -> Result<(), StorageError> {
    for (row_index, row) in grid.rows().iter().enumerate() {
        for (column_index, cell) in row.cells().iter().enumerate() {
            if matches!(cell.value(), refiners_core::CellValue::Number(number) if !number.is_finite()) {
                return Err(StorageError::new(format!(
                    "cell ({row_index}, {column_index}) contains a non-finite number"
                )));
            }
        }
    }
    Ok(())
}


#[cfg(all(test, feature = "duckdb-native"))]
fn query_persistent(path: &Path, sql: &str) -> Result<Grid, StorageError> {
    let bridge = refiners_core::DuckDbBridge::open_read_only(path)
        .map_err(|error| StorageError::new(error.to_string()))?;
    bridge
        .query_restricted(sql)
        .map_err(|error| StorageError::new(error.to_string()))
}


#[cfg(feature = "duckdb-native")]
fn delete_persistent(path: &Path) -> Result<(), StorageError> {
    reject_symlink(path)?;
    if std::fs::symlink_metadata(path).is_ok() {
        std::fs::remove_file(path).map_err(|error| {
            StorageError::new(format!("could not delete {}: {error}", path.display()))
        })?;
    }
    let wal = wal_path(path);
    reject_symlink(&wal)?;
    if std::fs::symlink_metadata(&wal).is_ok() {
        std::fs::remove_file(&wal).map_err(|error| {
            StorageError::new(format!("could not delete {}: {error}", wal.display()))
        })?;
    }
    Ok(())
}

#[cfg(not(feature = "duckdb-native"))]
fn delete_persistent(_path: &Path) -> Result<(), StorageError> {
    Err(StorageError::new(
        "persistent storage requires the duckdb-native feature",
    ))
}

#[cfg(feature = "duckdb-native")]
fn status_persistent(path: &Path) -> Result<StorageStatus, StorageError> {
    let metadata = std::fs::symlink_metadata(path).map_err(|error| {
        StorageError::new(format!("could not inspect {}: {error}", path.display()))
    })?;
    if metadata.file_type().is_symlink() {
        return Err(StorageError::new(format!(
            "refusing to operate on symlink {}",
            path.display()
        )));
    }
    let modified_unix_ms = metadata
        .modified()
        .ok()
        .and_then(|modified| modified.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis().min(u64::MAX as u128) as u64);
    Ok(StorageStatus {
        persistent: true,
        engine_version: Some(STORAGE_ENGINE_VERSION.to_string()),
        file_bytes: Some(metadata.len()),
        modified_unix_ms,
    })
}

#[cfg(not(feature = "duckdb-native"))]
fn status_persistent(_path: &Path) -> Result<StorageStatus, StorageError> {
    Err(StorageError::new(
        "persistent storage requires the duckdb-native feature",
    ))
}

#[cfg(feature = "duckdb-native")]
fn reject_symlink(path: &Path) -> Result<(), StorageError> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => Err(StorageError::new(format!(
            "refusing to operate on symlink {}",
            path.display()
        ))),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(StorageError::new(format!(
            "could not inspect {}: {error}",
            path.display()
        ))),
    }
}

#[cfg(feature = "duckdb-native")]
fn wal_path(path: &Path) -> PathBuf {
    let mut value = path.as_os_str().to_os_string();
    value.push(".wal");
    PathBuf::from(value)
}

#[cfg(all(feature = "duckdb-native", unix))]
fn create_private_directory(path: &Path) -> Result<(), StorageError> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .map_err(|error| {
            StorageError::new(format!(
                "could not create data directory {}: {error}",
                path.display()
            ))
        })
}

#[cfg(all(feature = "duckdb-native", not(unix)))]
fn create_private_directory(path: &Path) -> Result<(), StorageError> {
    std::fs::create_dir_all(path).map_err(|error| {
        StorageError::new(format!(
            "could not create data directory {}: {error}",
            path.display()
        ))
    })
}

#[cfg(all(feature = "duckdb-native", unix))]
fn restrict_directory(path: &Path) -> Result<(), StorageError> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).map_err(|error| {
        StorageError::new(format!("could not secure {}: {error}", path.display()))
    })
}

#[cfg(all(feature = "duckdb-native", not(unix)))]
fn restrict_directory(_path: &Path) -> Result<(), StorageError> {
    Ok(())
}

#[cfg(all(feature = "duckdb-native", unix))]
fn restrict_file(path: &Path) -> Result<(), StorageError> {
    use std::os::unix::fs::PermissionsExt;
    reject_symlink(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).map_err(|error| {
        StorageError::new(format!("could not secure {}: {error}", path.display()))
    })
}

#[cfg(all(feature = "duckdb-native", not(unix)))]
fn restrict_file(path: &Path) -> Result<(), StorageError> {
    reject_symlink(path)
}

#[cfg(all(test, feature = "duckdb-native"))]
mod tests {
    use super::*;
    use refiners_core::{
        CellValue, ColumnModel, Operation, Recon, ReconCandidate, ReconJudgment, Row,
    };

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            let mut bytes = [0u8; 12];
            getrandom::fill(&mut bytes).unwrap();
            let suffix: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
            let path = std::env::temp_dir().join(format!(
                "refiners-storage-{}-{suffix}",
                std::process::id()
            ));
            Self(path)
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn project() -> Project {
        let mut grid = Grid::with_rows(
            ColumnModel::new(vec![
                "name".to_string(),
                "score".to_string(),
                "active".to_string(),
            ])
            .unwrap(),
            vec![
                Row::from_values(vec![
                    CellValue::string("Alice"),
                    CellValue::number(10.0),
                    CellValue::Boolean(true),
                ]),
                Row::from_values(vec![
                    CellValue::string("Bob"),
                    CellValue::number(20.0),
                    CellValue::Boolean(false),
                ]),
            ],
        )
        .unwrap();
        grid.row_mut(0).unwrap().get_mut(0).unwrap().set_recon(Some(Recon {
            judgment: ReconJudgment::Matched,
            matched: Some(ReconCandidate {
                id: "Q1".to_string(),
                name: "Alice".to_string(),
                types: vec!["Q5".to_string()],
                score: 99.0,
            }),
            candidates: Vec::new(),
            service: "example".to_string(),
            error: None,
        }));
        grid.row_mut(1).unwrap().set_flagged(true);
        let mut history = History::new();
        history
            .execute(
                Operation::RenameColumn {
                    index: 0,
                    old: "name".to_string(),
                    new: "person".to_string(),
                },
                &mut grid,
            )
            .unwrap();
        let mut protection_mapping = ProtectionMapping::default();
        protection_mapping.pseudonymize(0, "Alice").unwrap();
        Project {
            grid,
            history,
            protection_mapping: Some(protection_mapping),
        }
    }

    // persistent round trip restores grid history and sql without persisting mapping
    #[test]
    fn persistent_rt_restores_grid_hist_sql_wo() {
        let directory = TestDirectory::new();
        let storage = ProjectStorage::open(directory.0.clone()).unwrap();
        let project = project();
        storage.save("people", &project).unwrap();

        let loaded = storage.load("people").unwrap();
        assert_eq!(loaded.grid, project.grid);
        assert_eq!(loaded.history, project.history);
        assert!(loaded.protection_mapping.is_none());
        assert_eq!(storage.load_all().unwrap().len(), 1);
        let status = storage.status("people").unwrap();
        assert!(status.persistent);
        assert_eq!(status.engine_version.as_deref(), Some("2.0.1"));
        assert!(status.file_bytes.unwrap() > 0);

        let path = storage.project_path("people").unwrap();
        let bridge = refiners_core::DuckDbBridge::open(&path).unwrap();
        let meta = read_meta(&bridge).unwrap();
        assert!(!meta.contains_key("protection_mapping_json"));
        let result = bridge
            .query("SELECT person FROM refine_grid ORDER BY person")
            .unwrap();
        assert_eq!(result.len(), 2);
        assert_eq!(result.row(0).unwrap().get(0).unwrap().value().to_string(), "Alice");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&directory.0).unwrap().permissions().mode() & 0o777,
                0o700
            );
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }

        storage.delete("people").unwrap();
        assert!(storage.load_all().unwrap().is_empty());
    }

    // legacy mapping metadata is ignored and cleared on save
    #[test]
    fn legacy_mapping_meta_ignored_cleared_save() {
        let directory = TestDirectory::new();
        let storage = ProjectStorage::open(directory.0.clone()).unwrap();
        let project = project();
        storage.save("people", &project).unwrap();

        let path = storage.project_path("people").unwrap();
        {
            let bridge = refiners_core::DuckDbBridge::open(&path).unwrap();
            put_meta(&bridge, "protection_mapping_json", "{\"entries\":[]}").unwrap();
        }

        let loaded = storage.load("people").unwrap();
        assert!(loaded.protection_mapping.is_none());

        storage.save("people", &loaded).unwrap();
        let bridge = refiners_core::DuckDbBridge::open(&path).unwrap();
        let meta = read_meta(&bridge).unwrap();
        assert!(!meta.contains_key("protection_mapping_json"));
    }

    // invalid numbers fail before creating a database
    #[test]
    fn inv_nums_fail_pre_creating_a_database() {
        let directory = TestDirectory::new();
        let storage = ProjectStorage::open(directory.0.clone()).unwrap();
        let mut project = project();
        project.grid.row_mut(0).unwrap().get_mut(1).unwrap().set_value(CellValue::Number(f64::NAN));
        let error = storage.save("bad", &project).unwrap_err();
        assert!(error.to_string().contains("non-finite"));
        assert!(!storage.project_path("bad").unwrap().exists());
    }

    #[test]
    fn ephemeral_storage_is_a_noop() {
        let storage = ProjectStorage::ephemeral();
        storage.save("people", &project()).unwrap();
        assert!(storage.load_all().unwrap().is_empty());
        assert!(!storage.status("people").unwrap().persistent);
    }

    // persistent query opens read only and blocks external access
    #[test]
    fn persistent_query_opens_read_blocks() {
        let directory = TestDirectory::new();
        let storage = ProjectStorage::open(directory.0.clone()).unwrap();
        storage.save("people", &project()).unwrap();

        let ok = storage
            .query("people", "SELECT person FROM refine_grid ORDER BY person")
            .unwrap();
        assert_eq!(ok.len(), 2);
        assert!(storage
            .query("people", "DELETE FROM refine_grid")
            .is_err());
        assert!(storage
            .query("people", "SELECT * FROM read_csv_auto('/etc/hostname')")
            .is_err());
        assert!(storage
            .query("people", "SET enable_external_access = true")
            .is_err());
    }

    // local storage open applies bounded async threads and keeps standard fsync
    #[test]
    fn local_io_tuning_and_ext_probe() {
        let directory = TestDirectory::new();
        let storage = ProjectStorage::open(directory.0.clone()).unwrap();
        storage.save("people", &project()).unwrap();

        let path = storage.project_path("people").unwrap();
        let bridge =
            refiners_core::DuckDbBridge::open_tuned(&path, LOCAL_ASYNC_THREADS, LOCAL_READ_AHEAD_DEPTH)
                .unwrap();
        let settings = bridge
            .query(
                "SELECT name, value FROM duckdb_settings() \
                 WHERE name IN ('async_threads', 'read_ahead_depth', 'fsync_mode') \
                 ORDER BY name",
            )
            .unwrap();
        assert_eq!(settings.len(), 3);
        assert_eq!(settings.row(0).unwrap().get(1).unwrap().value().to_string(), "2");
        assert_eq!(
            settings.row(1).unwrap().get(1).unwrap().value().to_string(),
            "STANDARD"
        );
        assert_eq!(settings.row(2).unwrap().get(1).unwrap().value().to_string(), "0");

        let exts = bridge.available_extensions().unwrap();
        assert!(exts.iter().any(|(name, installed)| name == "json" && *installed));
        assert!(exts.iter().any(|(name, installed)| name == "parquet" && *installed));
    }

    // save, load, status, and delete refuse symlink targets
    #[cfg(unix)]
    #[test]
    fn rejects_symlink_targets() {
        let directory = TestDirectory::new();
        let target_dir = TestDirectory::new();
        std::fs::create_dir_all(&target_dir.0).unwrap();
        let storage = ProjectStorage::open(directory.0.clone()).unwrap();
        let target = target_dir.0.join("outside.duckdb");
        std::fs::write(&target, b"outside").unwrap();
        let link = storage.project_path("evil").unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();

        assert!(storage.save("evil", &project()).is_err());
        assert!(storage.load("evil").is_err());
        assert!(storage.status("evil").is_err());
        assert!(storage.delete("evil").is_err());
        assert!(target.exists());
    }
}
