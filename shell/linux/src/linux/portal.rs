//! Portal connections carry the same identity as the desktop launcher.

use std::time::Duration;

use ashpd::{WindowIdentifier, zbus};

use super::{Message, send};

pub async fn connection() -> anyhow::Result<zbus::Connection> {
    let connection = zbus::Connection::session().await?;
    let registry = zbus::Proxy::new(
        &connection,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.host.portal.Registry",
    )
    .await?;
    // Older portals identify host applications themselves and have no registry.
    if let Err(error) = registry
        .call::<_, _, ()>(
            "Register",
            &(
                super::APP_ID,
                std::collections::HashMap::<&str, zbus::zvariant::Value<'_>>::new(),
            ),
        )
        .await
    {
        tracing::debug!(%error, "portal registry unavailable; using portal application detection");
    }
    Ok(connection)
}

/// Onda's window as the parent of a dialog the desktop shows, which then
/// opens above the window and not behind it. The window stays exported
/// until this is dropped.
pub(super) struct DialogParent {
    pub(super) window: WindowIdentifier,
    handle: String,
    events: async_channel::Sender<Message>,
}

impl DialogParent {
    /// `None` when the window is closed, and after a second without an
    /// answer, so a silent display does not hold the portal call back.
    pub(super) async fn ask(events: &async_channel::Sender<Message>) -> Option<Self> {
        let (reply, handle) = tokio::sync::oneshot::channel();
        send(events, Message::DialogParent(reply));
        let handle = tokio::time::timeout(Duration::from_secs(1), handle)
            .await
            .ok()?
            .ok()?;
        Some(Self {
            window: WindowIdentifier::from_xdg_foreign_exported(handle.clone()),
            handle,
            events: events.clone(),
        })
    }
}

impl Drop for DialogParent {
    fn drop(&mut self) {
        send(
            &self.events,
            Message::DialogParentReleased(std::mem::take(&mut self.handle)),
        );
    }
}
