use crate::ai::AiConfig;
use crate::auth::{AuthError, AuthState};
use crate::quotas::Quotas;
use crate::storage::{ProjectStorage, StorageError, StorageStatus};
pub(crate) use crate::storage::Project;
use crate::transport::EgressPolicy;
use refiners_core::ReconRegistry;
use std::collections::BTreeMap;
use std::fmt;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::RwLock;

#[derive(Clone)]
pub struct AppState {
    pub auth: AuthState,
    pub ai: AiConfig,
    pub egress: EgressPolicy,
    pub quotas: Quotas,
    pub(crate) storage: ProjectStorage,
    pub(crate) inner: Arc<RwLock<Inner>>,
}

pub(crate) struct Inner {
    pub projects: BTreeMap<String, Project>,
    pub recon: ReconRegistry,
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

    fn build(
        address: SocketAddr,
        egress: EgressPolicy,
        ai: AiConfig,
        storage: ProjectStorage,
        projects: BTreeMap<String, Project>,
    ) -> Result<Self, AuthError> {
        Ok(Self {
            auth: AuthState::new(address)?,
            ai,
            egress,
            quotas: Quotas::default(),
            storage,
            inner: Arc::new(RwLock::new(Inner {
                projects,
                recon: ReconRegistry::default(),
            })),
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
        let storage = self.storage.clone();
        let name = name.to_string();
        let project = project.clone();
        tokio::task::spawn_blocking(move || storage.save(&name, &project))
            .await
            .map_err(|error| StorageError::new(format!("storage task failed: {error}")))?
    }

    pub(crate) async fn delete_project(&self, name: &str) -> Result<(), StorageError> {
        if !self.storage.is_persistent() {
            return Ok(());
        }
        let storage = self.storage.clone();
        let name = name.to_string();
        tokio::task::spawn_blocking(move || storage.delete(&name))
            .await
            .map_err(|error| StorageError::new(format!("storage task failed: {error}")))?
    }

    pub(crate) async fn storage_status(&self, name: &str) -> Result<StorageStatus, StorageError> {
        if !self.storage.is_persistent() {
            return Ok(StorageStatus::default());
        }
        let storage = self.storage.clone();
        let name = name.to_string();
        tokio::task::spawn_blocking(move || storage.status(&name))
            .await
            .map_err(|error| StorageError::new(format!("storage task failed: {error}")))?
    }
}
