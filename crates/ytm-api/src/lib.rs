use std::future::Future;
use std::pin::Pin;

use ytm_core::{
    AccountInfo, AudioStreamInfo, HomeFeed, LikeStatus, Lyrics, NextQueue, PlaylistDetail,
    PlaylistSummary, SearchFilter, SearchResults, StreamResolver, Track, YtmError,
};

/// Async client for YouTube Music InnerTube API and LRCLIB synced lyrics.
#[derive(Debug, Clone)]
pub struct YtmClient {
    _private: (),
}

impl YtmClient {
    pub fn new() -> Result<Self, YtmError> {
        Ok(Self { _private: () })
    }

    pub async fn load_saved_session(&self) -> Result<Option<AccountInfo>, YtmError> {
        Ok(None)
    }

    pub async fn sign_in_from_input(&self, _raw_input: &str) -> Result<AccountInfo, YtmError> {
        Err(YtmError::NotImplemented("sign_in_from_input".into()))
    }

    pub async fn sign_out(&self) -> Result<(), YtmError> {
        Ok(())
    }

    pub async fn account_info(&self) -> Option<AccountInfo> {
        None
    }

    pub async fn is_authenticated(&self) -> bool {
        false
    }

    pub async fn get_home(&self, _continuation: Option<&str>) -> Result<HomeFeed, YtmError> {
        Err(YtmError::NotImplemented("get_home".into()))
    }

    pub async fn get_explore(&self) -> Result<HomeFeed, YtmError> {
        Err(YtmError::NotImplemented("get_explore".into()))
    }

    pub async fn get_liked_songs(
        &self,
        _continuation: Option<&str>,
    ) -> Result<PlaylistDetail, YtmError> {
        Err(YtmError::NotImplemented("get_liked_songs".into()))
    }

    pub async fn get_library_playlists(&self) -> Result<Vec<PlaylistSummary>, YtmError> {
        Err(YtmError::NotImplemented("get_library_playlists".into()))
    }

    pub async fn get_playlist(
        &self,
        _browse_id: &str,
        _continuation: Option<&str>,
    ) -> Result<PlaylistDetail, YtmError> {
        Err(YtmError::NotImplemented("get_playlist".into()))
    }

    pub async fn search(
        &self,
        _query: &str,
        _filter: SearchFilter,
    ) -> Result<SearchResults, YtmError> {
        Err(YtmError::NotImplemented("search".into()))
    }

    pub async fn rate_track(&self, _video_id: &str, _status: LikeStatus) -> Result<(), YtmError> {
        Err(YtmError::NotImplemented("rate_track".into()))
    }

    pub async fn get_next_queue(
        &self,
        _video_id: &str,
        _playlist_id: Option<&str>,
    ) -> Result<NextQueue, YtmError> {
        Err(YtmError::NotImplemented("get_next_queue".into()))
    }

    pub async fn resolve_audio_stream(
        &self,
        _video_id: &str,
        _force_refresh: bool,
    ) -> Result<AudioStreamInfo, YtmError> {
        Err(YtmError::NotImplemented("resolve_audio_stream".into()))
    }

    pub async fn get_lyrics(
        &self,
        _track: &Track,
        _lyrics_browse_id: Option<&str>,
    ) -> Result<Lyrics, YtmError> {
        Err(YtmError::NotImplemented("get_lyrics".into()))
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
