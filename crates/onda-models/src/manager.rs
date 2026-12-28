use std::collections::HashMap;
use std::fmt;
use std::fs::{File, OpenOptions, TryLockError};
use std::hash::Hash;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use onda_domain::download_progress::{ProgressThrottle, retry_delay};
use onda_domain::manifest::{ManifestFile, ModelManifest};
use onda_domain::migration::removed_download_folders;
use onda_domain::models::{FolderValidation, ModelError, ModelId};
use reqwest::StatusCode;
use reqwest::header::{CONTENT_RANGE, RANGE};
use tokio::io::AsyncWriteExt;
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

use crate::error::{Error, describe};
use crate::event::{DownloadEvent, DownloadEventKind};
use crate::integrity::{VERIFIED_MARKER, mark_verified, sha256_file, verify_folder};
use crate::remove::remove_descendant;
use crate::validate::{manifest_file_path, validate_folder};

/// First retry delay; doubles on every retry.
const RETRY_DELAY: Duration = Duration::from_secs(1);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// A stalled transfer fails (and retries) after this long without data.
const READ_TIMEOUT: Duration = Duration::from_secs(60);
/// Suffix of a file still downloading; renamed away once verified.
const PART_SUFFIX: &str = ".part";

/// Identifier for a downloadable model managed by [`ModelManager`].
pub trait ManagedModelId:
    Copy + Eq + Hash + fmt::Display + fmt::Debug + Send + Sync + 'static
{
    /// Stable folder-name identifier for the model.
    fn as_str(self) -> &'static str;
}

impl ManagedModelId for ModelId {
    fn as_str(self) -> &'static str {
        ModelId::as_str(self)
    }
}

type ManifestLookup<Id> = Box<dyn Fn(Id) -> Option<&'static ModelManifest> + Send + Sync>;
/// `None` while the download runs.
type Outcome = Option<Result<PathBuf, Error>>;

/// Downloads, validates, and deletes model folders under one models
/// directory. Cheap to clone; clones share downloads and the event channel.
/// Outcome of a download request: either the folder was already complete under
/// the manager's lock (so no download task ran or emitted events) or a download
/// task completed and emitted its own events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadOutcome {
    /// The folder was already complete; no download events were emitted.
    AlreadyComplete(PathBuf),
    /// A download task ran and emitted its own lifecycle events.
    Downloaded(PathBuf),
}

impl DownloadOutcome {
    /// The installed model folder path.
    pub fn path(self) -> PathBuf {
        match self {
            Self::AlreadyComplete(path) | Self::Downloaded(path) => path,
        }
    }
}

/// Manages downloadable models under `<data>/Models/` (DL-1..DL-15).
pub struct ModelManager<Id: ManagedModelId = ModelId> {
    inner: Arc<Inner<Id>>,
}

impl<Id: ManagedModelId> Clone for ModelManager<Id> {
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

struct Inner<Id: ManagedModelId> {
    models_dir: PathBuf,
    manifests: ManifestLookup<Id>,
    client: reqwest::Client,
    events: mpsc::UnboundedSender<DownloadEvent<Id>>,
    active: Mutex<HashMap<Id, ActiveEntry>>,
    retry_delay: Duration,
}

enum ActiveEntry {
    Downloading(Active),
    Deleting(Arc<DeletingState>),
}

struct DeletingState {
    done_tx: watch::Sender<bool>,
    sync: Arc<(Mutex<bool>, Condvar)>,
}

struct Active {
    token: CancellationToken,
    outcome: watch::Receiver<Outcome>,
}

enum DeleteFailure {
    BusyLocal,
    BusyExternal,
    Other(Error),
}

impl<Id: ManagedModelId> ModelManager<Id> {
    /// Creates a manager for `models_dir` (normally `<data>/Models`) and the
    /// receiver of its download events. `manifests` returns the files of a
    /// model, or `None` for models that download nothing; the backend owns it
    /// (MOD-1). Touches neither the disk nor the network.
    pub fn new(
        models_dir: impl Into<PathBuf>,
        manifests: impl Fn(Id) -> Option<&'static ModelManifest> + Send + Sync + 'static,
    ) -> Result<(ModelManager<Id>, mpsc::UnboundedReceiver<DownloadEvent<Id>>), Error> {
        ModelManager::build(models_dir.into(), Box::new(manifests), RETRY_DELAY, true)
    }

    pub(crate) fn build(
        models_dir: PathBuf,
        manifests: ManifestLookup<Id>,
        retry_delay: Duration,
        https_only: bool,
    ) -> Result<(ModelManager<Id>, mpsc::UnboundedReceiver<DownloadEvent<Id>>), Error> {
        let client = reqwest::Client::builder()
            .user_agent(concat!("Onda/", env!("CARGO_PKG_VERSION")))
            .https_only(https_only)
            .connect_timeout(CONNECT_TIMEOUT)
            .read_timeout(READ_TIMEOUT)
            .build()
            .map_err(|e| {
                Error::Io(format!(
                    "Could not create the HTTP client: {}",
                    describe(&e)
                ))
            })?;
        let (events, receiver) = mpsc::unbounded_channel();
        let inner = Inner {
            models_dir,
            manifests,
            client,
            events,
            active: Mutex::new(HashMap::new()),
            retry_delay,
        };
        Ok((
            ModelManager {
                inner: Arc::new(inner),
            },
            receiver,
        ))
    }

    /// The models directory. The app passes it to the shell's `Files` port to
    /// exclude it from backups.
    pub fn models_dir(&self) -> &Path {
        &self.inner.models_dir
    }

    /// Creates the models directory if needed, so it can be excluded from
    /// backups before the first download.
    pub fn create_models_dir(&self) -> Result<(), Error> {
        std::fs::create_dir_all(self.models_dir()).map_err(|e| {
            Error::Io(format!(
                "Could not create {}: {}",
                self.models_dir().display(),
                describe(&e)
            ))
        })
    }

    /// The folder of `model`: `<models_dir>/<model-id>`.
    pub fn model_dir(&self, model: Id) -> PathBuf {
        self.inner.model_dir(model)
    }

    /// Validates the folder of `model` against its manifest (DL-5); `None`
    /// for models that download nothing.
    pub fn validate(&self, model: Id) -> Option<FolderValidation> {
        let manifest = (self.inner.manifests)(model)?;
        Some(validate_folder(&self.model_dir(model), manifest))
    }

    /// Verifies the content of `model`'s folder against its manifest hashes
    /// before an engine reads it (ASR-6), unless the folder carries a
    /// current verification marker. Blocking; run it off the async runtime.
    /// `progress` receives the hashed share of the bytes while hashing. Models
    /// that download nothing pass.
    ///
    /// Fails with [`ModelError::IncompleteInstallation`] when a file is
    /// missing, corrupt, or unreadable, so the user is offered "Re-download
    /// Model" (DL-11).
    pub fn verify(&self, model: Id, progress: &mut dyn FnMut(f64)) -> Result<(), Error> {
        self.check_hashes(model, true, progress)
    }

    /// Hashes the installed files even if their verification marker is current.
    pub fn verify_contents(&self, model: Id) -> Result<(), Error> {
        self.check_hashes(model, false, &mut |_| {})
    }

    fn check_hashes(
        &self,
        model: Id,
        use_marker: bool,
        progress: &mut dyn FnMut(f64),
    ) -> Result<(), Error> {
        let Some(manifest) = (self.inner.manifests)(model) else {
            return Ok(());
        };
        let folder = self.model_dir(model);
        let _lock = if self.models_dir().exists() {
            let lock_path = self.inner.lock_path(model);
            let file = open_lock_file(&lock_path).map_err(|error| {
                Error::Io(format!(
                    "Could not lock {}: {}",
                    lock_path.display(),
                    describe(&error)
                ))
            })?;
            file.lock_shared().map_err(|error| {
                Error::Io(format!(
                    "Could not lock {}: {}",
                    lock_path.display(),
                    describe(&error)
                ))
            })?;
            Some(file)
        } else {
            None
        };
        verify_folder(&folder, manifest, use_marker, progress).map_err(|details| {
            tracing::error!(%model, %details, "model failed verification");
            ModelError::IncompleteInstallation {
                model_id: model.as_str().to_string(),
                details,
            }
            .into()
        })
    }

    /// Models in `ids` whose folders pass validation, in order (DL-5).
    /// Incomplete folders are logged and left out.
    pub fn downloaded_in(&self, ids: &[Id]) -> Vec<Id> {
        ids.iter()
            .copied()
            .filter(|&model| {
                let Some(validation) = self.validate(model) else {
                    return false;
                };
                if let (true, Some(details)) =
                    (validation.folder_exists, validation.failure_details())
                {
                    tracing::warn!(%model, %details, "ignoring incomplete model folder");
                }
                validation.is_complete()
            })
            .collect()
    }

    /// Whether `model` has a download task running.
    pub fn is_downloading(&self, model: Id) -> bool {
        matches!(
            self.inner.lock_active().get(&model),
            Some(ActiveEntry::Downloading(_))
        )
    }

    /// Downloads `model` and returns its folder once every file is on disk
    /// and verified (DL-1..DL-4). An installed model returns at once.
    /// A request for a model already downloading joins that
    /// download. Progress and the outcome are also reported as events.
    ///
    /// Dropping the returned future does not stop the download; use
    /// [`ModelManager::cancel`].
    pub async fn download(&self, model: Id) -> Result<PathBuf, Error> {
        self.fetch(model, false).await.map(DownloadOutcome::path)
    }

    /// Like [`ModelManager::download`], distinguishing an already-complete
    /// folder (which emits no manager events) from a completed download task.
    pub async fn download_or_complete(&self, model: Id) -> Result<DownloadOutcome, Error> {
        self.fetch(model, false).await
    }

    /// Checks and repairs installed files even when their sizes already match.
    pub async fn download_verified(&self, model: Id) -> Result<PathBuf, Error> {
        self.fetch(model, true).await.map(DownloadOutcome::path)
    }

    async fn fetch(&self, model: Id, check_existing: bool) -> Result<DownloadOutcome, Error> {
        enum FetchAction {
            Join {
                outcome: watch::Receiver<Outcome>,
                joinable: bool,
            },
            WaitDelete(watch::Receiver<bool>),
        }

        let manifest = (self.inner.manifests)(model).ok_or_else(|| ModelError::NotFound {
            model_id: model.as_str().to_string(),
        })?;
        loop {
            let action = {
                let mut active = self.inner.lock_active();
                match active.get(&model) {
                    Some(ActiveEntry::Downloading(running)) => FetchAction::Join {
                        outcome: running.outcome.clone(),
                        joinable: !running.token.is_cancelled(),
                    },
                    Some(ActiveEntry::Deleting(deleting)) => {
                        FetchAction::WaitDelete(deleting.done_tx.subscribe())
                    }
                    None => {
                        let folder = self.model_dir(model);
                        if !check_existing && validate_folder(&folder, manifest).is_complete() {
                            return Ok(DownloadOutcome::AlreadyComplete(folder));
                        }
                        let token = CancellationToken::new();
                        let (sender, outcome) = watch::channel(None);
                        active.insert(
                            model,
                            ActiveEntry::Downloading(Active {
                                token: token.clone(),
                                outcome: outcome.clone(),
                            }),
                        );
                        tokio::spawn(Arc::clone(&self.inner).run(model, manifest, token, sender));
                        FetchAction::Join {
                            outcome,
                            joinable: true,
                        }
                    }
                }
            };
            match action {
                FetchAction::WaitDelete(mut done_rx) => {
                    let _ = done_rx.wait_for(|done| *done).await;
                }
                FetchAction::Join { outcome, joinable } => {
                    let result = wait(outcome).await;
                    // a cancelled download still winding down is not joined: wait for
                    // it to end, then start a fresh one
                    if joinable {
                        return result.map(DownloadOutcome::Downloaded);
                    }
                }
            }
        }
    }

    /// Cancels the download of `model`, keeping partial data so the next
    /// attempt resumes (DL-3). Returns whether a download was running.
    pub fn cancel(&self, model: Id) -> bool {
        let active = self.inner.lock_active();
        let Some(ActiveEntry::Downloading(running)) = active.get(&model) else {
            return false;
        };
        tracing::info!(%model, "cancelling download");
        running.token.cancel();
        true
    }

    /// Deletes the folder of `model` (DL-9..DL-11), refusing anything that is
    /// not a strict descendant of the models directory (ARCH-12). Fails with
    /// [`ModelError::NotFound`] when there is no folder.
    pub fn delete(&self, model: Id) -> Result<(), Error> {
        self.delete_inner(model).map_err(|failure| match failure {
            DeleteFailure::BusyLocal | DeleteFailure::BusyExternal => {
                Error::Downloading(model.as_str().to_owned())
            }
            DeleteFailure::Other(error) => error,
        })
    }

    fn delete_inner(&self, model: Id) -> Result<(), DeleteFailure> {
        let state = loop {
            let sync = {
                let mut active = self.inner.lock_active();
                match active.get(&model) {
                    Some(ActiveEntry::Downloading(_)) => return Err(DeleteFailure::BusyLocal),
                    Some(ActiveEntry::Deleting(deleting)) => Arc::clone(&deleting.sync),
                    None => {
                        let (done_tx, _) = watch::channel(false);
                        let state = Arc::new(DeletingState {
                            done_tx,
                            sync: Arc::new((Mutex::new(false), Condvar::new())),
                        });
                        active.insert(model, ActiveEntry::Deleting(Arc::clone(&state)));
                        break state;
                    }
                }
            };
            let (lock, cv) = &*sync;
            let mut done = lock.lock().unwrap_or_else(PoisonError::into_inner);
            while !*done {
                done = cv.wait(done).unwrap_or_else(PoisonError::into_inner);
            }
        };
        let _guard = DeleteGuard {
            inner: &self.inner,
            model,
            state,
        };

        let folder = self.model_dir(model);
        let check_exists = || match std::fs::symlink_metadata(&folder) {
            Ok(_) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Err(DeleteFailure::Other(Error::from(ModelError::NotFound {
                    model_id: model.as_str().to_string(),
                })))
            }
            Err(error) => Err(DeleteFailure::Other(Error::Io(format!(
                "Could not read {}: {}",
                folder.display(),
                describe(&error)
            )))),
        };
        check_exists()?;
        let lock_path = self.inner.lock_path(model);
        let file = open_lock_file(&lock_path).map_err(|error| {
            DeleteFailure::Other(Error::Io(format!(
                "Could not lock {}: {}",
                lock_path.display(),
                describe(&error)
            )))
        })?;
        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(DeleteFailure::BusyExternal),
            Err(TryLockError::Error(error)) => {
                return Err(DeleteFailure::Other(Error::Io(format!(
                    "Could not lock {}: {}",
                    lock_path.display(),
                    describe(&error)
                ))));
            }
        }
        check_exists()?;
        remove_descendant(self.models_dir(), &folder).map_err(DeleteFailure::Other)?;
        tracing::info!(%model, "deleted model folder");
        Ok(())
    }

    /// Deletes the folder of `model`, if any, and downloads it again
    /// (DL-11). A deletion failure also reports a failed download. If a
    /// download is already running, its own task reports the outcome.
    pub async fn redownload(&self, model: Id) -> Result<PathBuf, Error> {
        self.redownload_or_complete(model)
            .await
            .map(DownloadOutcome::path)
    }

    /// Like [`ModelManager::redownload`], distinguishing an already-complete
    /// folder completed concurrently from a freshly run download task.
    pub async fn redownload_or_complete(&self, model: Id) -> Result<DownloadOutcome, Error> {
        let manager = self.clone();
        let deleted = tokio::task::spawn_blocking(move || manager.delete_inner(model))
            .await
            .map_err(|error| {
                DeleteFailure::Other(Error::Io(format!("Could not delete model folder: {error}")))
            })
            .and_then(|res| res);
        match deleted {
            Ok(()) | Err(DeleteFailure::Other(Error::Model(ModelError::NotFound { .. }))) => {}
            Err(DeleteFailure::BusyLocal) => {
                return Err(Error::Downloading(model.as_str().to_owned()));
            }
            Err(DeleteFailure::BusyExternal) => {
                let error = Error::Downloading(model.as_str().to_owned());
                self.inner.emit(
                    model,
                    DownloadEventKind::Failed {
                        error: error.to_string(),
                    },
                );
                return Err(error);
            }
            Err(DeleteFailure::Other(error)) => {
                self.inner.emit(
                    model,
                    DownloadEventKind::Failed {
                        error: error.to_string(),
                    },
                );
                return Err(error);
            }
        }
        self.download_or_complete(model).await
    }
}

impl ModelManager<ModelId> {
    /// Models whose folders pass validation, in catalog order (DL-5).
    /// Incomplete folders are logged and left out. Built-in engines are not
    /// included; `Catalog::downloaded` adds them.
    pub fn downloaded_models(&self) -> Vec<ModelId> {
        self.downloaded_in(&ModelId::ALL)
    }

    /// Deletes the folders of removed models (DL-15), as selected by
    /// [`removed_download_folders`] from `removed` (normally
    /// `onda_domain::migration::REMOVED_MODEL_IDS`). Failures are logged.
    /// Returns the folder names deleted.
    pub fn remove_obsolete(&self, removed: &[(&str, ModelId)]) -> Vec<String> {
        let entries = match std::fs::read_dir(self.models_dir()) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
            Err(error) => {
                tracing::warn!(%error, "could not list the models directory");
                return Vec::new();
            }
        };
        let names: Vec<String> = entries
            .filter_map(|entry| match entry {
                Ok(entry) => entry.file_name().into_string().ok(),
                Err(error) => {
                    tracing::warn!(%error, "could not list the models directory");
                    None
                }
            })
            .collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut deleted = Vec::new();
        for name in removed_download_folders(&names, removed) {
            match remove_descendant(self.models_dir(), &self.models_dir().join(name)) {
                Ok(()) => {
                    tracing::info!(folder = name, "deleted folder of a removed model");
                    deleted.push(name.to_string());
                }
                Err(error) => {
                    tracing::error!(folder = name, %error, "could not delete folder of a removed model");
                }
            }
        }
        self.remove_legacy_coreml();
        deleted
    }

    fn remove_legacy_coreml(&self) {
        for model in ModelId::ALL {
            let Some(manifest) = (self.inner.manifests)(model) else {
                continue;
            };
            let folder = self.model_dir(model);
            if !is_real_dir(&folder) || legacy_coreml_targets(&folder, model, manifest).is_empty() {
                continue;
            }
            let state = {
                let mut active = self.inner.lock_active();
                if active.contains_key(&model) {
                    continue;
                }
                let (done_tx, _) = watch::channel(false);
                let state = Arc::new(DeletingState {
                    done_tx,
                    sync: Arc::new((Mutex::new(false), Condvar::new())),
                });
                active.insert(model, ActiveEntry::Deleting(Arc::clone(&state)));
                state
            };
            let _guard = DeleteGuard {
                inner: &self.inner,
                model,
                state,
            };
            let lock_path = self.inner.lock_path(model);
            let file = match open_lock_file(&lock_path) {
                Ok(file) => file,
                Err(error) => {
                    tracing::warn!(%model, path = %lock_path.display(), %error, "could not lock model folder for legacy cleanup");
                    continue;
                }
            };
            match file.try_lock() {
                Ok(()) => {}
                Err(TryLockError::WouldBlock) => {
                    tracing::debug!(%model, "skipping legacy CoreML cleanup while model folder is locked");
                    continue;
                }
                Err(TryLockError::Error(error)) => {
                    tracing::warn!(%model, path = %lock_path.display(), %error, "could not lock model folder for legacy cleanup");
                    continue;
                }
            }
            remove_legacy_coreml_in_folder(self.models_dir(), &folder, model, manifest, true);
        }
    }
}

struct DeleteGuard<'a, Id: ManagedModelId> {
    inner: &'a Inner<Id>,
    model: Id,
    state: Arc<DeletingState>,
}

impl<Id: ManagedModelId> Drop for DeleteGuard<'_, Id> {
    fn drop(&mut self) {
        {
            let mut active = self.inner.lock_active();
            if matches!(active.get(&self.model), Some(ActiveEntry::Deleting(_))) {
                active.remove(&self.model);
            }
        }
        let _ = self.state.done_tx.send(true);
        let (lock, cv) = &*self.state.sync;
        let mut done = lock.lock().unwrap_or_else(PoisonError::into_inner);
        *done = true;
        cv.notify_all();
    }
}

fn legacy_coreml_entries(model: ModelId) -> &'static [&'static str] {
    match model {
        ModelId::ParakeetTdtV2 => &[
            "Preprocessor.mlmodelc",
            "Encoder.mlmodelc",
            "Decoder.mlmodelc",
            "JointDecision.mlmodelc",
            "parakeet_vocab.json",
            "config.json",
        ],
        ModelId::ParakeetUltra => &[
            "Preprocessor.mlmodelc",
            "Encoder.mlmodelc",
            "Decoder.mlmodelc",
            "JointDecisionv3.mlmodelc",
            "parakeet_vocab.json",
            "config.json",
        ],
        ModelId::ParakeetJapanese => &[
            "Preprocessor.mlmodelc",
            "Encoder.mlmodelc",
            "Decoderv2.mlmodelc",
            "Jointerv2.mlmodelc",
            "vocab.json",
            "config.json",
            "metadata.json",
        ],
        ModelId::ParakeetUnified => &[
            "parakeet_unified_encoder_streaming_70_7_7_int8.mlmodelc",
            "parakeet_unified_decoder.mlmodelc",
            "parakeet_unified_joint_decision_single_step.mlmodelc",
            "vocab.json",
            "metadata.json",
            "config.json",
        ],
        ModelId::CohereTranscribe2Nano => &[
            "q8/cohere_encoder.mlmodelc",
            "q8/cohere_decoder_cache_external_v3.mlmodelc",
            "q8/vocab.json",
        ],
        ModelId::SystemSpeech => &[],
    }
}

fn manifest_uses(manifest: &ModelManifest, rel: &str) -> bool {
    manifest.files.iter().any(|file| {
        file.path == rel
            || file
                .path
                .strip_prefix(rel)
                .is_some_and(|rest| rest.starts_with('/'))
    })
}

fn is_real_dir(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .is_ok_and(|meta| !meta.file_type().is_symlink() && meta.is_dir())
}

fn legacy_coreml_targets(folder: &Path, model: ModelId, manifest: &ModelManifest) -> Vec<PathBuf> {
    let mut targets = Vec::new();
    for rel in legacy_coreml_entries(model) {
        if manifest_uses(manifest, rel) {
            continue;
        }
        let rel_path = Path::new(rel);
        if let Some(parent) = rel_path.parent().filter(|p| !p.as_os_str().is_empty())
            && !is_real_dir(&folder.join(parent))
        {
            continue;
        }
        let path = folder.join(rel_path);
        if std::fs::symlink_metadata(&path).is_ok() {
            targets.push(path.clone());
        }
        if !rel.ends_with(".mlmodelc") {
            let part = part_path(&path);
            if std::fs::symlink_metadata(&part).is_ok() {
                targets.push(part);
            }
        }
    }
    targets
}

fn remove_legacy_coreml_in_folder(
    models_dir: &Path,
    folder: &Path,
    model: ModelId,
    manifest: &ModelManifest,
    prune_stale_marker_and_empty_dir: bool,
) {
    if !is_real_dir(folder) {
        return;
    }
    let mut removed_any = false;
    for target in legacy_coreml_targets(folder, model, manifest) {
        match remove_descendant(models_dir, &target) {
            Ok(()) => {
                tracing::info!(%model, path = %target.display(), "deleted obsolete CoreML artifact");
                removed_any = true;
            }
            Err(error) => {
                tracing::warn!(%model, path = %target.display(), %error, "could not delete obsolete CoreML artifact");
            }
        }
    }
    if model == ModelId::CohereTranscribe2Nano {
        let q8 = folder.join("q8");
        if is_real_dir(&q8) {
            let _ = std::fs::remove_dir(&q8);
        }
    }
    if prune_stale_marker_and_empty_dir
        && removed_any
        && !validate_folder(folder, manifest).is_complete()
    {
        let marker = folder.join(VERIFIED_MARKER);
        if std::fs::symlink_metadata(&marker).is_ok()
            && let Err(error) = remove_descendant(models_dir, &marker)
        {
            tracing::warn!(%model, path = %marker.display(), %error, "could not delete stale verification marker");
        }
        let _ = std::fs::remove_dir(folder);
    }
}

async fn wait(mut outcome: watch::Receiver<Outcome>) -> Result<PathBuf, Error> {
    match outcome.wait_for(Option::is_some).await {
        Ok(result) => result.clone().unwrap_or(Err(Error::Cancelled)),
        Err(_) => Err(Error::Download(
            "The download stopped unexpectedly.".to_string(),
        )),
    }
}

/// How one HTTP attempt at a file ended badly.
enum Attempt {
    Cancelled,
    /// Transient; the next attempt resumes from the partial file.
    Retry {
        message: String,
        timed_out: bool,
    },
    Fatal(Error),
}

impl Attempt {
    fn retry(error: &reqwest::Error) -> Attempt {
        Attempt::Retry {
            message: describe(error),
            timed_out: error.is_timeout(),
        }
    }
}

fn io_attempt(action: &str, path: &Path, error: &std::io::Error) -> Attempt {
    Attempt::Fatal(Error::Io(format!(
        "Could not {action} {}: {}",
        path.display(),
        describe(error)
    )))
}

impl<Id: ManagedModelId> Inner<Id> {
    fn model_dir(&self, model: Id) -> PathBuf {
        self.models_dir.join(model.as_str())
    }

    fn lock_path(&self, model: Id) -> PathBuf {
        self.models_dir.join(format!(".{}.lock", model.as_str()))
    }

    fn lock_active(&self) -> MutexGuard<'_, HashMap<Id, ActiveEntry>> {
        self.active.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn emit(&self, model: Id, kind: DownloadEventKind) {
        if self.events.send(DownloadEvent { model, kind }).is_err() {
            tracing::debug!(%model, "download event receiver dropped");
        }
    }

    /// The download task: one per model (DL-1).
    async fn run(
        self: Arc<Inner<Id>>,
        model: Id,
        manifest: &'static ModelManifest,
        token: CancellationToken,
        sender: watch::Sender<Outcome>,
    ) {
        let folder = self.model_dir(model);
        let lock_path = self.lock_path(model);
        tracing::info!(%model, total_bytes = manifest.total_size(), "download started");
        self.emit(model, DownloadEventKind::Started);
        let mut job = Job {
            inner: &self,
            model,
            token: &token,
            total: manifest.total_size(),
            start: Instant::now(),
            throttle: ProgressThrottle::new(),
        };
        let lock_token = token.clone();
        let locked =
            tokio::task::spawn_blocking(move || lock_model_blocking(&lock_path, &lock_token))
                .await
                .map_err(|error| Error::Io(format!("Could not lock model folder: {error}")))
                .and_then(|res| res);
        let result = match locked {
            Ok(_file_lock) => {
                if token.is_cancelled() {
                    Err(Error::Cancelled)
                } else {
                    job.fetch_all(manifest, &folder).await
                }
            }
            Err(error) => Err(error),
        };
        let elapsed_ms = job.start.elapsed().as_millis() as u64;
        let (result, event) = match result {
            Ok(()) => {
                tracing::info!(%model, elapsed_ms, "download finished");
                (Ok(folder), DownloadEventKind::Finished)
            }
            Err(Error::Cancelled) => {
                tracing::info!(%model, elapsed_ms, "download cancelled; partial data kept");
                (Err(Error::Cancelled), DownloadEventKind::Cancelled)
            }
            Err(error) => {
                // finished files were verified and stay for the next
                // download; fetch_file already dropped any bad partial data
                tracing::error!(%model, elapsed_ms, %error, "download failed");
                let event = DownloadEventKind::Failed {
                    error: error.to_string(),
                };
                (Err(error), event)
            }
        };
        // under the lock, so a new download of this model cannot emit its
        // start before this one's end
        {
            let mut active = self.lock_active();
            active.remove(&model);
            self.emit(model, event);
        }
        sender.send_replace(Some(result));
    }
}

/// One running download: its cancellation token and progress over the
/// model's total bytes, fed through the domain throttle (DL-2).
struct Job<'a, Id: ManagedModelId> {
    inner: &'a Inner<Id>,
    model: Id,
    token: &'a CancellationToken,
    total: u64,
    start: Instant,
    throttle: ProgressThrottle,
}

impl<Id: ManagedModelId> Job<'_, Id> {
    fn report(&mut self, bytes: u64) {
        let fraction = match self.total {
            0 => 1.0,
            total => bytes as f64 / total as f64,
        };
        if let Some(published) = self.throttle.accept(fraction, self.start.elapsed()) {
            self.inner
                .emit(self.model, DownloadEventKind::Progress(published));
        }
    }

    /// Fetches every file. When this run hashed all of them, marks the
    /// folder verified so the first load skips a second hash; unhashed files
    /// kept from an earlier run leave that to the load.
    async fn fetch_all(
        &mut self,
        manifest: &'static ModelManifest,
        folder: &Path,
    ) -> Result<(), Error> {
        if let Some(speech) = ModelId::parse(self.model.as_str())
            && is_real_dir(folder)
            && !legacy_coreml_targets(folder, speech, manifest).is_empty()
        {
            let models_dir = self.inner.models_dir.clone();
            let folder = folder.to_path_buf();
            let _ = tokio::task::spawn_blocking(move || {
                remove_legacy_coreml_in_folder(&models_dir, &folder, speech, manifest, false);
            })
            .await;
        }
        let mut done = 0;
        let mut fetched_all = true;
        for file in manifest.files {
            fetched_all &= self.fetch_file(manifest, file, folder, done).await?;
            done += file.size;
            self.report(done);
        }
        if let Some(details) = validate_folder(folder, manifest).failure_details() {
            return Err(ModelError::IncompleteInstallation {
                model_id: self.model.as_str().to_string(),
                details,
            }
            .into());
        }
        if fetched_all {
            mark_verified(folder, manifest);
        }
        Ok(())
    }

    /// Downloads one file to `<path>.part`, retrying with backoff, verifies
    /// its hash, and renames it into place. A file already in place with the
    /// right size is kept once its hash matches: a new revision can change a
    /// file's bytes but not its size. `done` is the byte count of the files
    /// before this one. Returns whether this call verified the file.
    async fn fetch_file(
        &mut self,
        manifest: &ModelManifest,
        file: &ManifestFile,
        folder: &Path,
        done: u64,
    ) -> Result<bool, Error> {
        let model = self.model;
        let dest = manifest_file_path(folder, file.path).ok_or_else(|| {
            tracing::error!(%model, path = file.path, "refusing unsafe manifest file path");
            Error::UnsafePath(PathBuf::from(file.path))
        })?;
        crate::validate::check_no_symlinks(folder, file.path).map_err(|_| {
            tracing::error!(%model, path = file.path, "refusing symlink inside models directory");
            Error::UnsafePath(dest.clone())
        })?;
        if file_len(&dest).await == Some(file.size) {
            let Some(want) = file.sha256 else {
                return Ok(false);
            };
            match verify_sha256(model, &dest, file.path, want, self.token).await {
                Ok(()) => return Ok(true),
                Err(Error::Download(_)) => tokio::fs::remove_file(&dest)
                    .await
                    .map_err(|e| Error::Io(format!("Could not delete {}: {e}", dest.display())))?,
                Err(error) => return Err(error),
            }
        }
        let part = part_path(&dest);
        if let Ok(meta) = tokio::fs::symlink_metadata(&part).await
            && meta.file_type().is_symlink()
        {
            return Err(Error::UnsafePath(part));
        }
        if let Some(parent) = dest.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| Error::Io(format!("Could not create {}: {e}", parent.display())))?;
            crate::validate::check_no_symlinks(folder, file.path)
                .map_err(|_| Error::UnsafePath(dest.clone()))?;
        }
        // If a previous run left a full-sized `.part` file, verify it before
        // entering the retry loop; if it is corrupt, remove it and download
        // fresh from byte 0 instead of failing immediately.
        if file_len(&part).await == Some(file.size) {
            let valid = match file.sha256 {
                Some(want) => {
                    match verify_sha256(model, &part, file.path, want, self.token).await {
                        Ok(()) => true,
                        Err(Error::Cancelled) => return Err(Error::Cancelled),
                        Err(error) => {
                            tracing::warn!(%model, path = file.path, %error, "discarding corrupt partial file and restarting");
                            let _ = discard(&part, error).await;
                            false
                        }
                    }
                }
                None => true,
            };
            if valid {
                tokio::fs::rename(&part, &dest)
                    .await
                    .map_err(|e| Error::Io(format!("Could not move {}: {e}", dest.display())))?;
                return Ok(true);
            }
        }
        let url = manifest.url(file);
        let mut retries = 0;
        loop {
            let (message, timed_out) = match self.fetch_attempt(&url, file, &part, done).await {
                Ok(()) => break,
                Err(Attempt::Cancelled) => return Err(Error::Cancelled),
                Err(Attempt::Fatal(error)) => return Err(discard(&part, error).await),
                Err(Attempt::Retry { message, timed_out }) => (message, timed_out),
            };
            let Some(delay) = retry_delay(retries, self.inner.retry_delay) else {
                return Err(match timed_out {
                    true => ModelError::DownloadTimedOut {
                        model_id: model.as_str().to_string(),
                    }
                    .into(),
                    false => {
                        Error::Download(format!("Could not download {}: {message}", file.path))
                    }
                });
            };
            retries += 1;
            tracing::warn!(%model, path = file.path, retry = retries, delay_ms = delay.as_millis() as u64, %message, "retrying file");
            tokio::select! {
                biased;
                () = self.token.cancelled() => return Err(Error::Cancelled),
                () = tokio::time::sleep(delay) => {}
            }
        }
        if let Some(want) = file.sha256 {
            match verify_sha256(model, &part, file.path, want, self.token).await {
                Ok(()) => {}
                Err(Error::Cancelled) => return Err(Error::Cancelled),
                Err(error) => return Err(discard(&part, error).await),
            }
        }
        tokio::fs::rename(&part, &dest)
            .await
            .map_err(|e| Error::Io(format!("Could not move {}: {e}", dest.display())))?;
        Ok(true)
    }

    /// One HTTP request for the rest of a file, resuming from the partial
    /// file with a Range request.
    async fn fetch_attempt(
        &mut self,
        url: &str,
        file: &ManifestFile,
        part: &Path,
        done: u64,
    ) -> Result<(), Attempt> {
        let model = self.model;
        let mut offset = match file_len(part).await {
            Some(len) if len == file.size => {
                // a previous run stopped between the last byte and the hash check
                return Ok(());
            }
            Some(len) if len < file.size => len,
            _ => 0,
        };
        let mut request = self.inner.client.get(url);
        if offset > 0 {
            tracing::info!(%model, path = file.path, offset, size = file.size, "resuming file");
            request = request.header(RANGE, format!("bytes={offset}-"));
        } else {
            tracing::debug!(%model, path = file.path, size = file.size, "downloading file");
        }
        let response = tokio::select! {
            biased;
            () = self.token.cancelled() => return Err(Attempt::Cancelled),
            response = request.send() => response.map_err(|e| Attempt::retry(&e))?,
        };
        let status = response.status();
        match status {
            StatusCode::PARTIAL_CONTENT if offset > 0 => {
                let want = format!("bytes {offset}-");
                let content_range = response
                    .headers()
                    .get(CONTENT_RANGE)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or_default();
                if !content_range.starts_with(&want) {
                    return Err(Attempt::Fatal(Error::Download(format!(
                        "Could not download {}: the server resumed at the wrong offset ({content_range})",
                        file.path
                    ))));
                }
            }
            StatusCode::OK => {
                if offset > 0 {
                    tracing::warn!(%model, path = file.path, "server ignored the range request; restarting file");
                }
                offset = 0;
            }
            StatusCode::RANGE_NOT_SATISFIABLE if offset > 0 => {
                tracing::warn!(%model, path = file.path, offset, "partial file rejected by the server; restarting file");
                if let Err(e) = tokio::fs::remove_file(part).await
                    && e.kind() != std::io::ErrorKind::NotFound
                {
                    return Err(io_attempt("delete", part, &e));
                }
                return Err(Attempt::Retry {
                    message: format!("HTTP {status}"),
                    timed_out: false,
                });
            }
            s if s.is_server_error()
                || s == StatusCode::TOO_MANY_REQUESTS
                || s == StatusCode::REQUEST_TIMEOUT =>
            {
                return Err(Attempt::Retry {
                    message: format!("HTTP {status}"),
                    timed_out: false,
                });
            }
            _ => {
                return Err(Attempt::Fatal(Error::Download(format!(
                    "Could not download {}: HTTP {status}",
                    file.path
                ))));
            }
        }
        self.write_body(response, file, part, offset, done).await
    }

    async fn write_body(
        &mut self,
        mut response: reqwest::Response,
        file: &ManifestFile,
        part: &Path,
        offset: u64,
        done: u64,
    ) -> Result<(), Attempt> {
        let opened = {
            let mut options = tokio::fs::OpenOptions::new();
            if offset == 0 {
                options.create(true).write(true).truncate(true);
            } else {
                options.append(true);
            }
            #[cfg(unix)]
            {
                options.custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32);
            }
            options.open(part).await
        };
        let mut out = opened.map_err(|e| io_attempt("open", part, &e))?;
        let mut written = offset;
        loop {
            let chunk = tokio::select! {
                biased;
                () = self.token.cancelled() => {
                    // let the in-flight write land so the partial file is a
                    // clean prefix for the next resume
                    if let Err(error) = out.flush().await {
                        tracing::warn!(path = %part.display(), %error, "could not flush partial file");
                    }
                    return Err(Attempt::Cancelled);
                }
                chunk = response.chunk() => chunk,
            };
            let bytes = match chunk {
                Ok(Some(bytes)) => bytes,
                Ok(None) => break,
                Err(error) => {
                    out.flush()
                        .await
                        .map_err(|e| io_attempt("write", part, &e))?;
                    return Err(Attempt::retry(&error));
                }
            };
            if written + bytes.len() as u64 > file.size {
                return Err(Attempt::Fatal(Error::Download(format!(
                    "Could not download {}: the server sent more than {} bytes",
                    file.path, file.size
                ))));
            }
            out.write_all(&bytes)
                .await
                .map_err(|e| io_attempt("write", part, &e))?;
            written += bytes.len() as u64;
            self.report(done + written);
        }
        out.flush()
            .await
            .map_err(|e| io_attempt("write", part, &e))?;
        out.sync_all()
            .await
            .map_err(|e| io_attempt("sync", part, &e))?;
        if written < file.size {
            return Err(Attempt::Retry {
                message: format!("connection closed after {written} of {} bytes", file.size),
                timed_out: false,
            });
        }
        Ok(())
    }
}

async fn verify_sha256<Id: ManagedModelId>(
    model: Id,
    part: &Path,
    path: &str,
    want: &str,
    token: &CancellationToken,
) -> Result<(), Error> {
    let start = Instant::now();
    let to_hash = part.to_path_buf();
    let hashing = tokio::task::spawn_blocking(move || sha256_file(&to_hash, &mut |_| {}));
    // a cancelled hash keeps running to the end, read-only, then is dropped
    let joined = tokio::select! {
        biased;
        () = token.cancelled() => return Err(Error::Cancelled),
        joined = hashing => joined,
    };
    let got = joined
        .map_err(|e| Error::Io(format!("Could not check {path}: {e}")))?
        .map_err(|e| Error::Io(format!("Could not check {path}: {}", describe(&e))))?;
    let elapsed_ms = start.elapsed().as_millis() as u64;
    if !got.eq_ignore_ascii_case(want) {
        tracing::error!(%model, path, want, got, "checksum mismatch");
        return Err(Error::Download(format!("Checksum mismatch for {path}")));
    }
    tracing::debug!(%model, path, elapsed_ms, "checksum verified");
    Ok(())
}

// a failure other than a dropped connection may have left bad data in
// `part`; a dropped connection leaves a clean prefix the next download
// resumes
async fn discard(part: &Path, error: Error) -> Error {
    match tokio::fs::remove_file(part).await {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            tracing::error!(path = %part.display(), error = %e, "could not delete partial file")
        }
    }
    error
}

async fn file_len(path: &Path) -> Option<u64> {
    let meta = tokio::fs::symlink_metadata(path).await.ok()?;
    meta.file_type().is_file().then_some(meta.len())
}

fn part_path(dest: &Path) -> PathBuf {
    let mut name = dest.as_os_str().to_os_string();
    name.push(PART_SUFFIX);
    PathBuf::from(name)
}

fn open_lock_file(path: &Path) -> std::io::Result<File> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    let mut options = OpenOptions::new();
    options.create(true).truncate(false).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
        options.custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32);
    }
    options.open(path)
}

fn lock_model_blocking(path: &Path, token: &CancellationToken) -> Result<File, Error> {
    let io_err = |error: &std::io::Error| {
        Error::Io(format!(
            "Could not lock {}: {}",
            path.display(),
            describe(error)
        ))
    };
    let file = open_lock_file(path).map_err(|error| io_err(&error))?;
    loop {
        if token.is_cancelled() {
            return Err(Error::Cancelled);
        }
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) => {
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(TryLockError::Error(error)) => return Err(io_err(&error)),
        }
    }
}
