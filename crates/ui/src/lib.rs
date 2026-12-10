//! Slint markup and view models. Never calls TDLib.

use tg_core::Startup;

slint::include_modules!();

/// Creates the main window showing the startup state.
pub fn main_window(state: &Startup) -> Result<MainWindow, slint::PlatformError> {
    let window = MainWindow::new()?;
    let (headline, details, failed) = describe(state);
    window.set_headline(headline.into());
    window.set_details(details.into());
    window.set_failed(failed);
    Ok(window)
}

fn describe(state: &Startup) -> (String, String, bool) {
    match state {
        Startup::Ready {
            version,
            commit_hash,
        } => (
            format!("TDLib {version}"),
            commit_hash.clone().unwrap_or_default(),
            false,
        ),
        Startup::Failed(error) => (
            "Не удалось запустить TDLib".to_owned(),
            error.to_string(),
            true,
        ),
    }
}
