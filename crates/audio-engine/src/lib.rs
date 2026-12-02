use std::sync::Arc;

use raw_window_handle::RawWindowHandle;
use tokio::runtime::Handle;
use tokio::sync::{broadcast, mpsc, watch};
use ytm_core::{AudioCommand, AudioEvent, PlaybackSnapshot, StreamResolver, YtmError};

/// Cloneable handle to the background audio playback engine actor.
#[derive(Clone)]
pub struct AudioEngineHandle {
    cmd_tx: mpsc::UnboundedSender<AudioCommand>,
    snapshot_rx: watch::Receiver<PlaybackSnapshot>,
}

impl AudioEngineHandle {
    pub fn spawn(
        _rt_handle: Handle,
        _resolver: Arc<dyn StreamResolver>,
        _window_handle: Option<RawWindowHandle>,
    ) -> Result<
        (
            Self,
            watch::Receiver<PlaybackSnapshot>,
            broadcast::Receiver<AudioEvent>,
        ),
        YtmError,
    > {
        let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel();
        let (_snapshot_tx, snapshot_rx) = watch::channel(PlaybackSnapshot::default());
        let (_event_tx, event_rx) = broadcast::channel(64);
        let handle = Self {
            cmd_tx,
            snapshot_rx: snapshot_rx.clone(),
        };
        Ok((handle, snapshot_rx, event_rx))
    }

    pub fn send(&self, cmd: AudioCommand) {
        let _ = self.cmd_tx.send(cmd);
    }

    pub fn snapshot(&self) -> PlaybackSnapshot {
        self.snapshot_rx.borrow().clone()
    }
}
