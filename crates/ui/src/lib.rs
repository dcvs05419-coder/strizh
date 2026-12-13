//! Slint markup and view models. Never calls TDLib.

use std::rc::Rc;

use tg_core::{Command, Screen, Step};

slint::include_modules!();

/// Creates the window. `on_command` is called on the UI thread and must not
/// block: hand the command to another thread through a channel.
pub fn main_window(
    on_command: impl Fn(Command) + 'static,
) -> Result<MainWindow, slint::PlatformError> {
    let window = MainWindow::new()?;
    let send: Rc<dyn Fn(Command)> = Rc::new(on_command);

    let handler = Rc::clone(&send);
    window.on_submit_credentials(move |api_id, api_hash, use_test_dc| {
        handler(Command::SubmitCredentials {
            api_id: api_id.to_string(),
            api_hash: api_hash.to_string(),
            use_test_dc,
        });
    });
    let handler = Rc::clone(&send);
    window.on_submit_phone(move |phone| handler(Command::SubmitPhone(phone.to_string())));
    let handler = Rc::clone(&send);
    window.on_submit_code(move |code| handler(Command::SubmitCode(code.to_string())));
    let handler = Rc::clone(&send);
    window.on_submit_password(move |password| {
        handler(Command::SubmitPassword(password.to_string()));
    });
    let handler = Rc::clone(&send);
    window.on_reset_credentials(move || handler(Command::ResetCredentials));
    let handler = send;
    window.on_log_out(move || handler(Command::LogOut));

    Ok(window)
}

/// Shows `screen` in `window`. Call it on the UI thread.
pub fn apply(window: &MainWindow, screen: &Screen) {
    let mut phone = "";
    let mut hint = "";
    let mut message = "";
    let step = match &screen.step {
        Step::Starting => 0,
        Step::NeedCredentials => 1,
        Step::Phone => 2,
        Step::Code { phone: shown } => {
            phone = shown;
            3
        }
        Step::Password { hint: shown } => {
            hint = shown;
            4
        }
        Step::Message(text) => {
            message = text;
            5
        }
        Step::LoggedIn => 6,
        Step::LoggingOut => 7,
    };
    window.set_phone(phone.into());
    window.set_hint(hint.into());
    window.set_message(message.into());
    window.set_error(screen.error.as_deref().unwrap_or_default().into());
    window.set_busy(screen.busy);
    window.set_step(step);
}
