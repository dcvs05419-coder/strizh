//! Android entry point: logging, start-up and shutdown.
#![cfg(target_os = "android")]

use anyhow::Context;
use slint::ComponentHandle;
use tg_core::{Backend, BackendError};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

struct Tdlib;

impl Backend for Tdlib {
    fn version(&self) -> Result<String, BackendError> {
        tdlib::version().map_err(|e| BackendError(e.to_string()))
    }

    fn commit_hash(&self) -> Result<String, BackendError> {
        tdlib::commit_hash().map_err(|e| BackendError(e.to_string()))
    }
}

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

fn run(app: slint::android::AndroidApp) -> anyhow::Result<()> {
    slint::android::init(app).context("cannot initialise the Slint platform")?;

    if let Err(error) = tdlib::set_log_verbosity_level(1) {
        tracing::warn!(%error, "cannot limit TDLib logging");
    }

    let state = tg_core::start(&Tdlib);
    tracing::info!(?state, "started");

    ui::main_window(&state)
        .context("cannot create the window")?
        .run()
        .context("event loop failed")
}
