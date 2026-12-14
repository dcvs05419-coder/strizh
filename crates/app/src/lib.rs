//! Android entry point: logging, start-up and shutdown.
#![cfg(target_os = "android")]

mod controller;
mod storage;

use std::time::Duration;

use anyhow::Context;
use slint::ComponentHandle;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

// SAFETY: `android-activity` looks this symbol up by name. It is the only
// `android_main` in the final library and has the expected signature.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
fn android_main(app: slint::android::AndroidApp) {
    init_logging();
    if let Err(error) = run(app) {
        tracing::error!(error = %format!("{error:#}"), "fatal error");
    }
}

fn init_logging() {
    // Without a log layer the app still works, so a failure here is ignored.
    if let Ok(layer) = tracing_android::layer("strizh") {
        let _ = tracing_subscriber::registry()
            .with(tracing_subscriber::filter::LevelFilter::INFO)
            .with(layer)
            .try_init();
    }
}

/// Seconds east of UTC. Android has no `/etc/localtime` for the standard
/// library, so the system `date` tool is asked; on any failure UTC is used.
fn local_utc_offset() -> i32 {
    std::process::Command::new("date")
        .arg("+%z")
        .output()
        .ok()
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .and_then(|text| tg_core::parse_utc_offset(&text))
        .unwrap_or(0)
}

fn run(app: slint::android::AndroidApp) -> anyhow::Result<()> {
    let root = app
        .internal_data_path()
        .context("the app has no private data directory")?;
    slint::android::init(app).context("cannot initialise the Slint platform")?;

    if let Err(error) = tdlib::set_log_verbosity_level(1) {
        tracing::warn!(%error, "cannot limit TDLib logging");
    }
    let footer = match tdlib::version() {
        Ok(version) => format!("TDLib {version}"),
        Err(_) => String::new(),
    };

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .context("cannot start the async runtime")?;
    let (command_tx, command_rx) = tokio::sync::mpsc::unbounded_channel();
    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel();

    let window = ui::main_window(move |command| {
        // The controller is gone only during shutdown.
        let _ = command_tx.send(command);
    })
    .context("cannot create the window")?;
    window.set_footer(footer.into());

    let controller = runtime.spawn(controller::run(
        storage::Storage::new(root),
        window.as_weak(),
        command_rx,
        shutdown_rx,
        local_utc_offset(),
    ));

    let result = window.run();

    // Ask TDLib to close and give it a few seconds to finish writing.
    let _ = shutdown_tx.send(());
    if runtime
        .block_on(tokio::time::timeout(Duration::from_secs(5), controller))
        .is_err()
    {
        tracing::warn!("TDLib did not close in time");
    }
    result.context("event loop failed")
}
