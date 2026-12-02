#![cfg_attr(
    all(not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]

mod app;
mod art_cache;
mod demo;
mod icons;
mod theme;
mod views;

use std::path::PathBuf;
use std::sync::Arc;

use audio_engine::AudioEngineHandle;
use raw_window_handle::HasWindowHandle;
use tracing_subscriber::EnvFilter;
use ytm_api::YtmClient;
use ytm_core::StreamResolver;

use crate::app::{CliOptions, YtMusicApp};
use crate::demo::DemoView;

enum ParseOutcome {
    Run(CliOptions),
    Help,
}

fn parse_cli_args<I>(args: I) -> Result<ParseOutcome, String>
where
    I: IntoIterator<Item = String>,
{
    let mut iter = args.into_iter().skip(1);
    let mut opts = CliOptions::default();

    while let Some(arg) = iter.next() {
        if arg == "--help" || arg == "-h" {
            return Ok(ParseOutcome::Help);
        } else if arg == "--screenshot" {
            let path = iter
                .next()
                .ok_or_else(|| "missing <path> after --screenshot".to_owned())?;
            opts.screenshot = Some(PathBuf::from(path));
        } else if let Some(path) = arg.strip_prefix("--screenshot=") {
            if path.is_empty() {
                return Err("missing <path> in --screenshot=<path>".to_owned());
            }
            opts.screenshot = Some(PathBuf::from(path));
        } else if arg == "--demo-view" {
            let val = iter
                .next()
                .ok_or_else(|| "missing view name after --demo-view".to_owned())?;
            let view = DemoView::parse(&val).ok_or_else(|| {
                format!(
                    "unknown --demo-view '{val}'; expected home, liked, playlists, karaoke, or auth"
                )
            })?;
            opts.demo_view = Some(view);
        } else if let Some(val) = arg.strip_prefix("--demo-view=") {
            let view = DemoView::parse(val).ok_or_else(|| {
                format!(
                    "unknown --demo-view '{val}'; expected home, liked, playlists, karaoke, or auth"
                )
            })?;
            opts.demo_view = Some(view);
        } else {
            return Err(format!("unknown argument '{arg}' (use --help for usage)"));
        }
    }

    Ok(ParseOutcome::Run(opts))
}

fn print_usage() {
    println!(
        "YT Music Fast — Ultra-low-overhead native desktop YouTube Music client\n\n\
         USAGE:\n\
         \tyt-music-fast [OPTIONS]\n\n\
         OPTIONS:\n\
         \t--screenshot <path>                            Render, save PNG screenshot, and exit\n\
         \t--demo-view <home|liked|playlists|karaoke|auth> Seed deterministic demo data for UI preview\n\
         \t-h, --help                                     Print this help message"
    );
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = match parse_cli_args(std::env::args()) {
        Ok(ParseOutcome::Run(opts)) => opts,
        Ok(ParseOutcome::Help) => {
            print_usage();
            return Ok(());
        }
        Err(err) => {
            eprintln!("error: {err}");
            std::process::exit(2);
        }
    };

    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info,winit=warn,eframe=warn,egui_glow=warn"));
    tracing_subscriber::fmt().with_env_filter(filter).init();

    // Compact 2-worker Tokio runtime for minimal idle footprint during gaming.
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("ytm-async")
        .enable_all()
        .build()?;
    let rt_handle = rt.handle().clone();

    let viewport = egui::ViewportBuilder::default()
        .with_title("YT Music Fast")
        .with_inner_size([1280.0, 800.0])
        .with_min_inner_size([960.0, 620.0])
        .with_icon(theme::generate_app_icon());

    let native_options = eframe::NativeOptions {
        viewport,
        persist_window: cli.screenshot.is_none(),
        ..Default::default()
    };

    eframe::run_native(
        "YT Music Fast",
        native_options,
        Box::new(move |cc| {
            theme::configure_context(&cc.egui_ctx);

            let window_handle = cc.window_handle().ok().map(|h| h.as_raw());
            let client = Arc::new(YtmClient::new()?);
            let resolver: Arc<dyn StreamResolver> = client.clone();
            let (engine, snapshot_rx, event_rx) =
                AudioEngineHandle::spawn(rt_handle.clone(), resolver, window_handle)?;

            Ok(Box::new(YtMusicApp::new(
                &cc.egui_ctx,
                rt_handle,
                client,
                engine,
                snapshot_rx,
                event_rx,
                cli,
            )))
        }),
    )
    .map_err(|err| -> Box<dyn std::error::Error> { err.to_string().into() })?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cli_screenshot_and_demo_view() {
        let out = parse_cli_args([
            "yt-music-fast".into(),
            "--screenshot".into(),
            "/tmp/out.png".into(),
            "--demo-view".into(),
            "karaoke".into(),
        ])
        .expect("parse args");

        match out {
            ParseOutcome::Run(opts) => {
                assert_eq!(opts.screenshot, Some(PathBuf::from("/tmp/out.png")));
                assert_eq!(opts.demo_view, Some(DemoView::Karaoke));
            }
            ParseOutcome::Help => panic!("unexpected help"),
        }
    }

    #[test]
    fn parses_equals_syntax_and_rejects_invalid_demo_view() {
        let out = parse_cli_args([
            "yt-music-fast".into(),
            "--demo-view=auth".into(),
            "--screenshot=/tmp/a.png".into(),
        ])
        .expect("parse = syntax");
        match out {
            ParseOutcome::Run(opts) => {
                assert_eq!(opts.demo_view, Some(DemoView::Auth));
                assert_eq!(opts.screenshot, Some(PathBuf::from("/tmp/a.png")));
            }
            ParseOutcome::Help => panic!("unexpected help"),
        }

        assert!(parse_cli_args(["yt-music-fast".into(), "--demo-view".into(), "bogus".into()]).is_err());
    }
}
