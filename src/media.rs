use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus,
};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MediaState {
    pub has_session: bool,
    pub is_playing: bool,
    pub title: String,
    pub artist: String,
    pub source: String,
}

#[derive(Debug, Clone, Copy)]
pub enum MediaCommand {
    PlayPause,
    Next,
    Prev,
}

pub struct MediaController {
    state: Arc<Mutex<MediaState>>,
    tx: Sender<MediaCommand>,
}

impl MediaController {
    pub fn start() -> Self {
        let state = Arc::new(Mutex::new(MediaState::default()));
        let worker_state = Arc::clone(&state);
        let (tx, rx): (Sender<MediaCommand>, Receiver<MediaCommand>) = mpsc::channel();

        thread::spawn(move || unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let mut manager: Option<GlobalSystemMediaTransportControlsSessionManager> = None;

            loop {
                if manager.is_none() {
                    manager = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
                        .ok()
                        .and_then(|op| op.get().ok());
                }

                // Drain any pending commands immediately
                let mut had_cmd = false;
                while let Ok(cmd) = rx.try_recv() {
                    had_cmd = true;
                    if let Some(ref mgr) = manager {
                        if let Ok(session) = mgr.GetCurrentSession() {
                            match cmd {
                                MediaCommand::PlayPause => {
                                    if let Ok(op) = session.TryTogglePlayPauseAsync() {
                                        let _ = op.get();
                                    }
                                }
                                MediaCommand::Next => {
                                    if let Ok(op) = session.TrySkipNextAsync() {
                                        let _ = op.get();
                                    }
                                }
                                MediaCommand::Prev => {
                                    if let Ok(op) = session.TrySkipPreviousAsync() {
                                        let _ = op.get();
                                    }
                                }
                            }
                        }
                    }
                }

                if had_cmd {
                    thread::sleep(Duration::from_millis(80));
                }

                let next_state = read_media_state(manager.as_ref());
                if let Ok(mut guard) = worker_state.lock() {
                    *guard = next_state;
                }

                // Wait for next command or periodic refresh
                match rx.recv_timeout(Duration::from_millis(650)) {
                    Ok(cmd) => {
                        if let Some(ref mgr) = manager {
                            if let Ok(session) = mgr.GetCurrentSession() {
                                match cmd {
                                    MediaCommand::PlayPause => {
                                        if let Ok(op) = session.TryTogglePlayPauseAsync() {
                                            let _ = op.get();
                                        }
                                    }
                                    MediaCommand::Next => {
                                        if let Ok(op) = session.TrySkipNextAsync() {
                                            let _ = op.get();
                                        }
                                    }
                                    MediaCommand::Prev => {
                                        if let Ok(op) = session.TrySkipPreviousAsync() {
                                            let _ = op.get();
                                        }
                                    }
                                }
                            }
                        }
                        thread::sleep(Duration::from_millis(70));
                        let updated = read_media_state(manager.as_ref());
                        if let Ok(mut guard) = worker_state.lock() {
                            *guard = updated;
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }

            CoUninitialize();
        });

        Self { state, tx }
    }

    pub fn snapshot(&self) -> MediaState {
        self.state
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn send(&self, cmd: MediaCommand) {
        let _ = self.tx.send(cmd);
    }
}

fn read_media_state(
    manager: Option<&GlobalSystemMediaTransportControlsSessionManager>,
) -> MediaState {
    let Some(mgr) = manager else {
        return MediaState::default();
    };
    let Ok(session) = mgr.GetCurrentSession() else {
        return MediaState::default();
    };

    let is_playing = session
        .GetPlaybackInfo()
        .ok()
        .and_then(|info| info.PlaybackStatus().ok())
        .map(|s| s == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
        .unwrap_or(false);

    let source_raw = session
        .SourceAppUserModelId()
        .map(|h| h.to_string_lossy())
        .unwrap_or_default();
    let source = friendly_source_name(&source_raw);

    let (title, artist) = session
        .TryGetMediaPropertiesAsync()
        .ok()
        .and_then(|op| op.get().ok())
        .map(|props| {
            let t = props
                .Title()
                .map(|h| h.to_string_lossy())
                .unwrap_or_default();
            let a = props
                .Artist()
                .map(|h| h.to_string_lossy())
                .unwrap_or_default();
            (t, a)
        })
        .unwrap_or_default();

    if title.is_empty() && artist.is_empty() {
        return MediaState::default();
    }

    MediaState {
        has_session: true,
        is_playing,
        title,
        artist,
        source,
    }
}

fn friendly_source_name(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("spotify") {
        "Spotify".to_string()
    } else if lower.contains("chrome") {
        "Chrome".to_string()
    } else if lower.contains("msedge") || lower.contains("edge") {
        "Edge".to_string()
    } else if lower.contains("firefox") {
        "Firefox".to_string()
    } else if lower.contains("brave") {
        "Brave".to_string()
    } else if lower.contains("opera") {
        "Opera".to_string()
    } else if lower.contains("vlc") {
        "VLC".to_string()
    } else if lower.contains("applemusic") || lower.contains("itunes") {
        "Apple Music".to_string()
    } else if lower.contains("zune") || lower.contains("mediaplayer") {
        "Media Player".to_string()
    } else {
        let base = raw
            .rsplit(['\\', '!'])
            .next()
            .unwrap_or(raw)
            .trim_end_matches(".exe")
            .trim_end_matches(".EXE");
        if base.is_empty() {
            "Medya".to_string()
        } else {
            base.to_string()
        }
    }
}
