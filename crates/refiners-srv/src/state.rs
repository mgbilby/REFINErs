use crate::ai::AiConfig;
use crate::auth::{AuthError, AuthState};
use crate::quotas::Quotas;
pub(crate) use crate::storage::Project;
use crate::storage::{ProjectStorage, StorageError, StorageStatus};
use crate::transport::EgressPolicy;
use refiners_core::ReconRegistry;
use std::collections::BTreeMap;
use std::fmt;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};
use tokio::sync::{Notify, RwLock};

pub const DEFAULT_SAVE_DEBOUNCE_MS: u64 = 2000;
const MAX_DEBOUNCE_MULTIPLIER: u32 = 5;
const ERROR_RETRY_BACKOFF: Duration = Duration::from_secs(5);
const MAX_FLUSH_RETRIES: usize = 4;

#[derive(Clone)]
pub struct AppState {
    pub auth: AuthState,
    pub ai: AiConfig,
    pub egress: EgressPolicy,
    pub quotas: Quotas,
    pub(crate) db_dir: Option<PathBuf>,
    pub(crate) ui_dir: Option<PathBuf>,
    pub(crate) storage: ProjectStorage,
    pub(crate) inner: Arc<RwLock<Inner>>,
    persistence: Arc<PersistenceCoordinator>,
}

pub(crate) struct Inner {
    pub projects: BTreeMap<String, Project>,
    pub recon: ReconRegistry,
}

struct DirtyEntry {
    generation: u64,
    first_dirty: Instant,
    last_dirty: Instant,
    retry_after: Option<Instant>,
}

struct DirtyTracker {
    next_generation: u64,
    entries: BTreeMap<String, DirtyEntry>,
    sync_saves: bool,
    debounce: Duration,
    worker_started: bool,
    #[cfg(test)]
    flush_writes: u64,
}

impl DirtyTracker {
    fn new(debounce: Duration, sync_saves: bool) -> Self {
        Self {
            next_generation: 0,
            entries: BTreeMap::new(),
            sync_saves,
            debounce,
            worker_started: false,
            #[cfg(test)]
            flush_writes: 0,
        }
    }

    fn mark_dirty(&mut self, name: &str) -> u64 {
        self.next_generation = self.next_generation.wrapping_add(1);
        let generation = self.next_generation;
        let now = Instant::now();
        if let Some(entry) = self.entries.get_mut(name) {
            entry.generation = generation;
            entry.last_dirty = now;
            entry.retry_after = None;
        } else {
            self.entries.insert(
                name.to_string(),
                DirtyEntry {
                    generation,
                    first_dirty: now,
                    last_dirty: now,
                    retry_after: None,
                },
            );
        }
        generation
    }

    fn clear_if_gen(&mut self, name: &str, generation: u64) {
        if self
            .entries
            .get(name)
            .is_some_and(|entry| entry.generation == generation)
        {
            self.entries.remove(name);
        }
    }

    fn clear_if_gen_at_most(&mut self, name: &str, max_generation: u64) {
        if self
            .entries
            .get(name)
            .is_some_and(|entry| entry.generation <= max_generation)
        {
            self.entries.remove(name);
        }
    }

    fn due_at(entry: &DirtyEntry, debounce: Duration) -> Instant {
        if let Some(retry_after) = entry.retry_after {
            return retry_after;
        }
        let trailing = entry.last_dirty + debounce;
        let capped = entry.first_dirty + debounce.saturating_mul(MAX_DEBOUNCE_MULTIPLIER);
        trailing.min(capped)
    }

    fn next_flush_delay(&self) -> Option<Duration> {
        let now = Instant::now();
        self.entries
            .values()
            .map(|entry| Self::due_at(entry, self.debounce))
            .min()
            .map(|deadline| deadline.saturating_duration_since(now))
    }

    fn due_entries(&self, force: bool) -> Vec<(String, u64)> {
        let now = Instant::now();
        self.entries
            .iter()
            .filter(|(_, entry)| force || Self::due_at(entry, self.debounce) <= now)
            .map(|(name, entry)| (name.clone(), entry.generation))
            .collect()
    }

    fn mark_retry_later(&mut self, name: &str, generation: u64) {
        if let Some(entry) = self.entries.get_mut(name) {
            if entry.generation == generation {
                entry.retry_after = Some(Instant::now() + self.debounce.max(ERROR_RETRY_BACKOFF));
            }
        }
    }
}

struct PersistenceCoordinator {
    storage: ProjectStorage,
    inner: Arc<RwLock<Inner>>,
    dirty: Mutex<DirtyTracker>,
    notify: Arc<Notify>,
    flush_lock: tokio::sync::Mutex<()>,
}

impl PersistenceCoordinator {
    fn new(storage: ProjectStorage, inner: Arc<RwLock<Inner>>) -> Self {
        let sync_saves = storage.sync_saves();
        Self {
            storage,
            inner,
            dirty: Mutex::new(DirtyTracker::new(
                Duration::from_millis(DEFAULT_SAVE_DEBOUNCE_MS),
                sync_saves,
            )),
            notify: Arc::new(Notify::new()),
            flush_lock: tokio::sync::Mutex::new(()),
        }
    }

    fn lock_dirty(&self) -> MutexGuard<'_, DirtyTracker> {
        self.dirty
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn is_sync_saves(&self) -> bool {
        self.lock_dirty().sync_saves
    }

    fn set_sync_saves(&self, sync: bool) {
        self.lock_dirty().sync_saves = sync;
        self.notify.notify_one();
    }

    fn set_debounce(&self, debounce: Duration) {
        self.lock_dirty().debounce = debounce;
        self.notify.notify_one();
    }

    fn mark_dirty(&self, name: &str) -> u64 {
        self.lock_dirty().mark_dirty(name)
    }

    fn cancel_dirty(&self, name: &str) {
        self.lock_dirty().entries.remove(name);
    }

    fn dirty_generation(&self, name: &str) -> Option<u64> {
        self.lock_dirty().entries.get(name).map(|entry| entry.generation)
    }

    fn ensure_worker_started(self: &Arc<Self>) {
        if !self.storage.is_persistent() {
            return;
        }
        let mut dirty = self.lock_dirty();
        if dirty.worker_started || dirty.sync_saves {
            return;
        }
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            dirty.worker_started = true;
            let weak = Arc::downgrade(self);
            let notify = Arc::clone(&self.notify);
            drop(dirty);
            handle.spawn(background_flush_loop(weak, notify));
        }
    }

    fn next_flush_delay(&self) -> Option<Duration> {
        self.lock_dirty().next_flush_delay()
    }

    async fn flush_one(self: &Arc<Self>, name: &str, force_target: Option<u64>) -> Result<(), StorageError> {
        for _ in 0..MAX_FLUSH_RETRIES {
            let Some(captured_gen) = self.dirty_generation(name) else {
                return Ok(());
            };
            if let Some(target_gen) = force_target {
                if captured_gen > target_gen {
                    // A newer mutation superseded the snapshot requested; still check only up to target.
                    return Ok(());
                }
            }
            let project = {
                let inner = self.inner.read().await;
                inner.projects.get(name).cloned()
            };
            let Some(project) = project else {
                self.lock_dirty().clear_if_gen(name, captured_gen);
                return Ok(());
            };
            let coord = Arc::clone(self);
            let name_owned = name.to_string();
            let save_result = tokio::task::spawn_blocking(move || {
                coord.storage.save_if(&name_owned, &project, || {
                    coord.dirty_generation(&name_owned) == Some(captured_gen)
                })
            })
            .await
            .map_err(|error| StorageError::new(format!("storage task failed: {error}")))?;
            match save_result {
                Ok(true) => {
                    let mut dirty = self.lock_dirty();
                    dirty.clear_if_gen(name, captured_gen);
                    #[cfg(test)]
                    {
                        dirty.flush_writes += 1;
                    }
                    return Ok(());
                }
                Ok(false) => {
                    // Entry was cancelled or superseded by a newer generation; loop if target still pending.
                    if force_target.is_none() {
                        return Ok(());
                    }
                }
                Err(error) => {
                    self.lock_dirty().mark_retry_later(name, captured_gen);
                    return Err(error);
                }
            }
        }
        Ok(())
    }

    async fn flush_due(self: &Arc<Self>, force: bool) -> Result<(), StorageError> {
        let _guard = self.flush_lock.lock().await;
        let due = self.lock_dirty().due_entries(force);
        let mut first_error: Option<StorageError> = None;
        for (name, target_gen) in due {
            let target = if force { Some(target_gen) } else { None };
            if let Err(error) = self.flush_one(&name, target).await {
                if !force {
                    eprintln!("refiners-srv: background save failed for {name:?}: {error}");
                }
                if first_error.is_none() {
                    first_error = Some(error);
                }
            }
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

impl Drop for PersistenceCoordinator {
    fn drop(&mut self) {
        self.notify.notify_waiters();
        if !self.storage.is_persistent() {
            return;
        }
        let entries = {
            let dirty = self
                .dirty
                .get_mut()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if dirty.entries.is_empty() {
                return;
            }
            std::mem::take(&mut dirty.entries)
        };
        let Ok(inner) = self.inner.try_read() else {
            eprintln!("refiners-srv: skipped shutdown flush because project state was locked");
            return;
        };
        for name in entries.into_keys() {
            if let Some(project) = inner.projects.get(&name) {
                if let Err(error) = self.storage.save(&name, project) {
                    eprintln!("refiners-srv: shutdown flush failed for {name:?}: {error}");
                }
            }
        }
    }
}

async fn background_flush_loop(weak: Weak<PersistenceCoordinator>, notify: Arc<Notify>) {
    loop {
        let notified = notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        let sleep_for = match weak.upgrade() {
            Some(coord) => coord.next_flush_delay(),
            None => return,
        };
        match sleep_for {
            None => {
                notified.await;
            }
            Some(Duration::ZERO) => {
                let Some(coord) = weak.upgrade() else {
                    return;
                };
                let _ = coord.flush_due(false).await;
            }
            Some(delay) => {
                tokio::select! {
                    _ = tokio::time::sleep(delay) => {}
                    _ = notified => {}
                }
            }
        }
    }
}

#[derive(Debug)]
pub enum AppStateError {
    Auth(AuthError),
    Storage(StorageError),
}

impl fmt::Display for AppStateError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Auth(error) => write!(formatter, "{error}"),
            Self::Storage(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for AppStateError {}

impl From<AuthError> for AppStateError {
    fn from(error: AuthError) -> Self {
        Self::Auth(error)
    }
}

impl From<StorageError> for AppStateError {
    fn from(error: StorageError) -> Self {
        Self::Storage(error)
    }
}

impl AppState {
    pub fn new(address: SocketAddr) -> Result<Self, AuthError> {
        Self::with_egress(address, EgressPolicy::default())
    }

    pub fn with_egress(address: SocketAddr, egress: EgressPolicy) -> Result<Self, AuthError> {
        Self::with_services(address, egress, AiConfig::default())
    }

    pub fn with_services(
        address: SocketAddr,
        egress: EgressPolicy,
        ai: AiConfig,
    ) -> Result<Self, AuthError> {
        Self::build(
            address,
            egress,
            ai,
            ProjectStorage::ephemeral(),
            BTreeMap::new(),
        )
    }

    pub fn with_persistent_services(
        address: SocketAddr,
        egress: EgressPolicy,
        ai: AiConfig,
        directory: PathBuf,
    ) -> Result<Self, AppStateError> {
        let storage = ProjectStorage::open(directory)?;
        let projects = storage.load_all()?;
        Ok(Self::build(address, egress, ai, storage, projects)?)
    }

    pub fn with_db_dir(mut self, dir: PathBuf) -> Self {
        self.db_dir = Some(dir);
        self
    }

    pub fn with_ui_dir(mut self, dir: PathBuf) -> Self {
        self.ui_dir = Some(dir);
        self
    }

    pub fn with_save_debounce(self, debounce: Duration) -> Self {
        self.persistence.set_debounce(debounce);
        self
    }

    pub fn with_sync_saves(mut self, sync: bool) -> Self {
        self.storage.set_sync_saves(sync);
        self.persistence.set_sync_saves(sync);
        self
    }

    fn build(
        address: SocketAddr,
        egress: EgressPolicy,
        ai: AiConfig,
        storage: ProjectStorage,
        projects: BTreeMap<String, Project>,
    ) -> Result<Self, AuthError> {
        let inner = Arc::new(RwLock::new(Inner {
            projects,
            recon: ReconRegistry::default(),
        }));
        let persistence = Arc::new(PersistenceCoordinator::new(
            storage.clone(),
            Arc::clone(&inner),
        ));
        Ok(Self {
            auth: AuthState::new(address)?,
            ai,
            egress,
            quotas: Quotas::default(),
            db_dir: None,
            ui_dir: None,
            storage,
            inner,
            persistence,
        })
    }

    pub(crate) async fn save_project(
        &self,
        name: &str,
        project: &Project,
    ) -> Result<(), StorageError> {
        if !self.storage.is_persistent() {
            return Ok(());
        }
        if self.persistence.is_sync_saves() {
            let pre_gen = self.persistence.lock_dirty().next_generation;
            let storage = self.storage.clone();
            let name_owned = name.to_string();
            let project = project.clone();
            tokio::task::spawn_blocking(move || storage.save(&name_owned, &project))
                .await
                .map_err(|error| StorageError::new(format!("storage task failed: {error}")))??;
            let mut dirty = self.persistence.lock_dirty();
            dirty.clear_if_gen_at_most(name, pre_gen);
            #[cfg(test)]
            {
                dirty.flush_writes += 1;
            }
            return Ok(());
        }
        self.storage.validate_name(name)?;
        self.persistence.mark_dirty(name);
        self.persistence.ensure_worker_started();
        self.persistence.notify.notify_one();
        Ok(())
    }

    pub(crate) async fn flush_project(&self, name: &str) -> Result<(), StorageError> {
        if !self.storage.is_persistent() {
            return Ok(());
        }
        let target_gen = match self.persistence.dirty_generation(name) {
            Some(generation) => generation,
            None => return Ok(()),
        };
        let _guard = self.persistence.flush_lock.lock().await;
        self.persistence.flush_one(name, Some(target_gen)).await
    }

    pub async fn flush_all(&self) -> Result<(), StorageError> {
        if !self.storage.is_persistent() {
            return Ok(());
        }
        self.persistence.flush_due(true).await
    }

    pub(crate) async fn delete_project(&self, name: &str) -> Result<(), StorageError> {
        if !self.storage.is_persistent() {
            return Ok(());
        }
        let storage = self.storage.clone();
        let persistence = Arc::clone(&self.persistence);
        let name = name.to_string();
        tokio::task::spawn_blocking(move || {
            storage.delete_after(&name, || persistence.cancel_dirty(&name))
        })
        .await
        .map_err(|error| StorageError::new(format!("storage task failed: {error}")))?
    }

    pub(crate) async fn storage_status(&self, name: &str) -> Result<StorageStatus, StorageError> {
        if !self.storage.is_persistent() {
            return Ok(StorageStatus::default());
        }
        self.flush_project(name).await?;
        let storage = self.storage.clone();
        let name = name.to_string();
        tokio::task::spawn_blocking(move || storage.status(&name))
            .await
            .map_err(|error| StorageError::new(format!("storage task failed: {error}")))?
    }

    #[cfg(all(test, feature = "duckdb-native"))]
    pub(crate) fn flush_writes(&self) -> u64 {
        self.persistence.lock_dirty().flush_writes
    }

    #[cfg(all(test, feature = "duckdb-native"))]
    pub(crate) fn dirty_count(&self) -> usize {
        self.persistence.lock_dirty().entries.len()
    }
}

#[cfg(all(test, feature = "duckdb-native"))]
mod tests {
    use super::*;
    use refiners_core::{CellValue, ColumnModel, Grid, History, Row};

    struct TestDir(PathBuf);

    impl TestDir {
        fn new() -> Self {
            let mut bytes = [0u8; 12];
            getrandom::fill(&mut bytes).unwrap();
            let suffix: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
            Self(std::env::temp_dir().join(format!("refiners-state-{}-{suffix}", std::process::id())))
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn sample_project(label: &str) -> Project {
        let grid = Grid::with_rows(
            ColumnModel::new(vec!["name".to_string()]).unwrap(),
            vec![Row::from_values(vec![CellValue::string(label)])],
        )
        .unwrap();
        Project {
            grid,
            history: History::new(),
            protection_mapping: None,
        }
    }

    fn persistent_state(dir: &std::path::Path) -> AppState {
        AppState::with_persistent_services(
            "127.0.0.1:0".parse().unwrap(),
            EgressPolicy::default(),
            AiConfig::default(),
            dir.to_path_buf(),
        )
        .unwrap()
    }

    // rapid debounced saves coalesce into one write with latest state on flush_all
    #[tokio::test]
    async fn dirty_coalesce_writes_latest_flush() {
        let dir = TestDir::new();
        let state = persistent_state(&dir.0).with_save_debounce(Duration::from_secs(60));
        for idx in 0..20 {
            let proj = sample_project(&format!("v{idx}"));
            let mut inner = state.inner.write().await;
            inner.projects.insert("p".to_string(), proj);
            let proj_ref = inner.projects.get("p").unwrap();
            state.save_project("p", proj_ref).await.unwrap();
        }
        assert_eq!(state.dirty_count(), 1);
        assert_eq!(state.flush_writes(), 0);
        state.flush_all().await.unwrap();
        assert_eq!(state.dirty_count(), 0);
        assert_eq!(state.flush_writes(), 1);
        let loaded = state.storage.load("p").unwrap();
        assert_eq!(
            loaded.grid.row(0).unwrap().get(0).unwrap().value().to_string(),
            "v19"
        );
    }

    // background debounce timer flushes coalesced mutations automatically
    #[tokio::test]
    async fn debounce_timer_flushes_automatically() {
        let dir = TestDir::new();
        let state = persistent_state(&dir.0).with_save_debounce(Duration::from_millis(40));
        for idx in 0..5 {
            let proj = sample_project(&format!("t{idx}"));
            let mut inner = state.inner.write().await;
            inner.projects.insert("auto".to_string(), proj);
            let proj_ref = inner.projects.get("auto").unwrap();
            state.save_project("auto", proj_ref).await.unwrap();
        }
        assert_eq!(state.flush_writes(), 0);
        let deadline = Instant::now() + Duration::from_secs(5);
        while state.dirty_count() > 0 && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(state.dirty_count(), 0);
        assert_eq!(state.flush_writes(), 1);
        let loaded = state.storage.load("auto").unwrap();
        assert_eq!(
            loaded.grid.row(0).unwrap().get(0).unwrap().value().to_string(),
            "t4"
        );
    }

    // sync mode writes through to duckdb immediately on every save
    #[tokio::test]
    async fn sync_mode_writes_immediately() {
        let dir = TestDir::new();
        let state = persistent_state(&dir.0).with_sync_saves(true);
        let proj = sample_project("now");
        {
            let mut inner = state.inner.write().await;
            inner.projects.insert("s".to_string(), proj);
            let proj_ref = inner.projects.get("s").unwrap();
            state.save_project("s", proj_ref).await.unwrap();
        }
        assert_eq!(state.dirty_count(), 0);
        assert_eq!(state.flush_writes(), 1);
        let loaded = state.storage.load("s").unwrap();
        assert_eq!(
            loaded.grid.row(0).unwrap().get(0).unwrap().value().to_string(),
            "now"
        );
    }

    // deleting a dirty project cancels pending flush cleanly without writing
    #[tokio::test]
    async fn delete_cancels_pending_dirty_entry() {
        let dir = TestDir::new();
        let state = persistent_state(&dir.0).with_save_debounce(Duration::from_secs(60));
        {
            let mut inner = state.inner.write().await;
            inner.projects.insert("temp".to_string(), sample_project("gone"));
            let proj_ref = inner.projects.get("temp").unwrap();
            state.save_project("temp", proj_ref).await.unwrap();
            assert_eq!(state.dirty_count(), 1);
            state.delete_project("temp").await.unwrap();
            inner.projects.remove("temp");
        }
        assert_eq!(state.dirty_count(), 0);
        state.flush_all().await.unwrap();
        assert_eq!(state.flush_writes(), 0);
        assert!(!dir.0.join("temp.duckdb").exists());
    }
}
