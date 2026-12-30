//! Local GGUF cleanup adapter: combines [`ModelManager<CleanupModelId>`] with
//! [`LocalCleanupClient`] (`onda-cleanup-helper`).

use std::sync::Arc;

use onda_app::seams::{BoxFuture, CleanupTransport, DownloadUpdateKind};
use onda_cleanup_local::{CleanupModelId, LocalCleanupClient, model_file};
use onda_domain::cleanup::{CleanupError, CleanupRequest, LocalModelStatus};
use onda_models::{DownloadEvent, DownloadEventKind, DownloadOutcome, ModelManager};
use tokio::runtime::Handle;
use tokio::sync::mpsc::UnboundedReceiver;

/// Receives local cleanup model download lifecycle updates.
pub type LocalDownloadListener = Arc<dyn Fn(DownloadUpdateKind) + Send + Sync>;

/// Manages downloading, verifying, deleting, and invoking Onda's built-in
/// local GGUF cleanup model (`Onda Cleanup 68M`).
pub struct LocalCleanup {
    manager: ModelManager<CleanupModelId>,
    client: LocalCleanupClient,
    runtime: Handle,
    listener: LocalDownloadListener,
}

impl LocalCleanup {
    /// Creates an adapter backed by `manager` and a fresh [`LocalCleanupClient`].
    pub fn new(
        manager: ModelManager<CleanupModelId>,
        runtime: Handle,
        listener: LocalDownloadListener,
    ) -> Self {
        Self {
            manager,
            client: LocalCleanupClient::new(),
            runtime,
            listener,
        }
    }

    /// Current on-disk / download availability of the local cleanup model.
    pub fn status(&self) -> LocalModelStatus {
        let id = CleanupModelId::OndaCleanup68m;
        if self.manager.is_downloading(id) {
            return LocalModelStatus::Downloading;
        }
        if self
            .manager
            .validate(id)
            .is_some_and(|validation| validation.is_complete())
        {
            return LocalModelStatus::Ready;
        }
        LocalModelStatus::NotDownloaded
    }

    /// Starts or joins downloading the local cleanup model.
    pub fn start_download(&self) {
        let id = CleanupModelId::OndaCleanup68m;
        let manager = self.manager.clone();
        let listener = self.listener.clone();
        self.runtime.spawn(async move {
            match manager.download_or_complete(id).await {
                Ok(DownloadOutcome::AlreadyComplete(_)) => {
                    listener(DownloadUpdateKind::Finished);
                }
                Ok(DownloadOutcome::Downloaded(_)) => {}
                Err(error) => {
                    tracing::warn!(%error, model = id.as_str(), "local cleanup download ended");
                }
            }
        });
    }

    /// Cancels an active download, keeping partial data for resume.
    pub fn cancel_download(&self) {
        self.manager.cancel(CleanupModelId::OndaCleanup68m);
    }

    /// Unloads any running helper and deletes the local cleanup model folder.
    pub fn delete(&self) -> Result<(), String> {
        let client = self.client.clone();
        self.runtime.block_on(client.unload());
        self.manager
            .delete(CleanupModelId::OndaCleanup68m)
            .map_err(|error| error.to_string())
    }

    /// Verifies the installed model file (cached via verification marker) and
    /// runs cleanup through the isolated helper subprocess.
    pub async fn clean(
        &self,
        transcript: &str,
        app_name: Option<&str>,
    ) -> Result<String, CleanupError> {
        clean_with(&self.manager, &self.client, transcript, app_name).await
    }
}

async fn clean_with(
    manager: &ModelManager<CleanupModelId>,
    client: &LocalCleanupClient,
    transcript: &str,
    app_name: Option<&str>,
) -> Result<String, CleanupError> {
    let id = CleanupModelId::OndaCleanup68m;
    let verify_manager = manager.clone();
    let verified = tokio::task::spawn_blocking(move || verify_manager.verify(id, &mut |_| {}))
        .await
        .map_err(|error| CleanupError::Transport(error.to_string()))?;
    if let Err(error) = verified {
        return Err(CleanupError::Transport(error.to_string()));
    }
    let path = model_file(id, &manager.model_dir(id));
    client.clean(&path, transcript, app_name).await
}

impl CleanupTransport for LocalCleanup {
    fn send(&self, request: CleanupRequest) -> BoxFuture<'static, Result<String, CleanupError>> {
        let manager = self.manager.clone();
        let client = self.client.clone();
        Box::pin(async move {
            clean_with(
                &manager,
                &client,
                &request.transcript,
                request.app_name.as_deref(),
            )
            .await
        })
    }

    fn local_model_status(&self) -> LocalModelStatus {
        self.status()
    }

    fn start_local_model_download(&self) {
        self.start_download();
    }

    fn cancel_local_model_download(&self) {
        self.cancel_download();
    }

    fn delete_local_model(&self) -> Result<(), String> {
        self.delete()
    }
}

/// Forwards local cleanup manager events to `listener` on `runtime`.
pub fn forward_local_download_events(
    runtime: &Handle,
    mut events: UnboundedReceiver<DownloadEvent<CleanupModelId>>,
    listener: LocalDownloadListener,
) {
    runtime.spawn(async move {
        while let Some(event) = events.recv().await {
            let kind = match event.kind {
                DownloadEventKind::Started => DownloadUpdateKind::Started,
                DownloadEventKind::Progress(progress) => DownloadUpdateKind::Progress(progress),
                DownloadEventKind::Finished => DownloadUpdateKind::Finished,
                DownloadEventKind::Cancelled => DownloadUpdateKind::Cancelled,
                DownloadEventKind::Failed { error } => DownloadUpdateKind::Failed { error },
            };
            listener(kind);
        }
    });
}
