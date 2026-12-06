pub mod actions;
pub mod auth;
pub mod browse;
pub mod browser_auth;
pub mod cipher;
pub mod client;
pub mod lyrics;
pub mod player;
pub mod search;

pub use browser_auth::{detect_installed_browsers, BrowserEngine, DetectedBrowser};

#[cfg(test)]
mod tests;

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use tracing::warn;
use ytm_core::{
    AccountInfo, ArtistDetail, AudioQuality, AudioStreamInfo, HomeFeed, LikeStatus, Lyrics,
    NextQueue, PlaylistDetail, PlaylistSummary, SearchFilter, SearchResults, StreamResolver, Track,
    YtmError,
};

use crate::client::InnerClient;

/// Async client for YouTube Music InnerTube API and LRCLIB synced lyrics.
#[derive(Debug, Clone)]
pub struct YtmClient {
    inner: Arc<InnerClient>,
}

impl YtmClient {
    pub fn new() -> Result<Self, YtmError> {
        let inner = InnerClient::new()?;
        Ok(Self { inner })
    }

    pub fn set_audio_quality(&self, quality: AudioQuality) {
        self.inner.set_audio_quality(quality);
    }

    pub fn audio_quality(&self) -> AudioQuality {
        self.inner.audio_quality()
    }

    /// Proactively warms the web player cipher (disk cache + `iframe_api` check + persistent JS
    /// runtime) and guest `visitorData` in the background so first-track Play is immediate.
    pub async fn warmup_playback(&self) {
        self.inner.warmup_playback().await;
    }

    pub async fn load_saved_session(&self) -> Result<Option<AccountInfo>, YtmError> {
        let Some(mut session) = auth::load_session_from_disk()? else {
            return Ok(None);
        };

        match actions::verify_account_menu(&self.inner, &session).await {
            Ok(account) => {
                session.account = Some(account.clone());
                if let Err(err) = auth::save_session_to_disk(&session) {
                    warn!(error = %err, "failed to refresh cached account metadata in session.json");
                }
                let mut guard = self.inner.session.write().await;
                *guard = Some(session);
                drop(guard);
                self.inner.invalidate_session_caches().await;
                Ok(Some(account))
            }
            Err(YtmError::AuthRequired(reason)) => {
                warn!(reason = %reason, "saved session expired or invalid; continuing in guest mode");
                let mut guard = self.inner.session.write().await;
                *guard = None;
                drop(guard);
                self.inner.invalidate_session_caches().await;
                Ok(None)
            }
            Err(err) => Err(err),
        }
    }

    pub async fn sign_in_from_input(&self, raw_input: &str) -> Result<AccountInfo, YtmError> {
        let mut session = auth::parse_auth_input(raw_input)?;
        let account = actions::verify_account_menu(&self.inner, &session).await?;
        session.account = Some(account.clone());
        auth::save_session_to_disk(&session)?;

        let mut guard = self.inner.session.write().await;
        *guard = Some(session);
        drop(guard);
        self.inner.invalidate_session_caches().await;
        Ok(account)
    }

    pub async fn sign_in_with_browser(
        &self,
        browser: &DetectedBrowser,
        cancel: Arc<std::sync::atomic::AtomicBool>,
    ) -> Result<AccountInfo, YtmError> {
        browser_auth::sign_in_with_browser(&self.inner, browser, cancel).await
    }

    pub async fn sign_out(&self) -> Result<(), YtmError> {
        {
            let mut guard = self.inner.session.write().await;
            *guard = None;
        }
        self.inner.invalidate_session_caches().await;
        auth::delete_session_on_disk()
    }

    pub async fn account_info(&self) -> Option<AccountInfo> {
        self.inner
            .session
            .read()
            .await
            .as_ref()
            .and_then(|s| s.account.clone())
    }

    pub async fn is_authenticated(&self) -> bool {
        self.inner.session.read().await.is_some()
    }

    pub async fn get_home(&self, continuation: Option<&str>) -> Result<HomeFeed, YtmError> {
        browse::get_home(&self.inner, continuation).await
    }

    pub async fn get_explore(&self) -> Result<HomeFeed, YtmError> {
        browse::get_explore(&self.inner).await
    }

    pub async fn get_liked_songs(
        &self,
        continuation: Option<&str>,
    ) -> Result<PlaylistDetail, YtmError> {
        browse::get_liked_songs(&self.inner, continuation).await
    }

    pub async fn get_library_playlists(&self) -> Result<Vec<PlaylistSummary>, YtmError> {
        browse::get_library_playlists(&self.inner).await
    }

    pub async fn get_playlist(
        &self,
        browse_id: &str,
        continuation: Option<&str>,
    ) -> Result<PlaylistDetail, YtmError> {
        browse::get_playlist(&self.inner, browse_id, continuation).await
    }

    pub async fn get_artist(&self, browse_id: &str) -> Result<ArtistDetail, YtmError> {
        browse::get_artist(&self.inner, browse_id).await
    }

    pub async fn resolve_artist_browse_id(
        &self,
        artist_name: &str,
    ) -> Result<Option<String>, YtmError> {
        search::resolve_artist_browse_id(&self.inner, artist_name).await
    }

    pub async fn search(
        &self,
        query: &str,
        filter: SearchFilter,
    ) -> Result<SearchResults, YtmError> {
        search::search(&self.inner, query, filter).await
    }

    pub async fn rate_track(&self, video_id: &str, status: LikeStatus) -> Result<(), YtmError> {
        actions::rate_track(&self.inner, video_id, status).await
    }

    pub async fn get_next_queue(
        &self,
        video_id: &str,
        playlist_id: Option<&str>,
    ) -> Result<NextQueue, YtmError> {
        player::get_next_queue(&self.inner, video_id, playlist_id).await
    }

    pub async fn resolve_audio_stream(
        &self,
        video_id: &str,
        force_refresh: bool,
    ) -> Result<AudioStreamInfo, YtmError> {
        player::resolve_audio_stream(&self.inner, video_id, force_refresh).await
    }

    pub async fn get_lyrics(
        &self,
        track: &Track,
        lyrics_browse_id: Option<&str>,
    ) -> Result<Lyrics, YtmError> {
        lyrics::get_lyrics(&self.inner, track, lyrics_browse_id).await
    }
}

impl StreamResolver for YtmClient {
    fn resolve_stream<'a>(
        &'a self,
        video_id: &'a str,
        force_refresh: bool,
    ) -> Pin<Box<dyn Future<Output = Result<AudioStreamInfo, YtmError>> + Send + 'a>> {
        Box::pin(async move { self.resolve_audio_stream(video_id, force_refresh).await })
    }
}
