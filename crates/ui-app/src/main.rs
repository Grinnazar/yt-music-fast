use std::sync::Arc;

use audio_engine::AudioEngineHandle;
use ytm_api::YtmClient;
use ytm_core::StreamResolver;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt::init();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let client = Arc::new(YtmClient::new()?);
    let resolver: Arc<dyn StreamResolver> = client;
    let (_engine, _snap_rx, _evt_rx) = AudioEngineHandle::spawn(rt.handle().clone(), resolver, None)?;
    tracing::info!("yt-music-fast scaffold ready");
    Ok(())
}
