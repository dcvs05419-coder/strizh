//! Slint markup and view models. Never calls TDLib.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;

use slint::{Image, ModelRc, SharedString, VecModel};
use tg_core::{ChatsView, Command, ListStatus, Screen, Step};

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
    let handler = Rc::clone(&send);
    window.on_log_out(move || handler(Command::LogOut));
    let handler = Rc::clone(&send);
    window.on_select_tab(move |index| {
        handler(Command::SelectTab(usize::try_from(index).unwrap_or(0)));
    });
    let handler = send;
    window.on_retry_chats(move || handler(Command::RetryChats));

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

thread_local! {
    /// Decoded avatars by file path, so a redraw does not read files again.
    static AVATARS: RefCell<HashMap<String, Image>> = RefCell::new(HashMap::new());
}

fn avatar(path: &str) -> Option<Image> {
    AVATARS.with(|cache| {
        if let Some(image) = cache.borrow().get(path) {
            return Some(image.clone());
        }
        let image = Image::load_from_path(Path::new(path)).ok()?;
        cache.borrow_mut().insert(path.to_owned(), image.clone());
        Some(image)
    })
}

fn initials(title: &str) -> String {
    let mut letters = title
        .split_whitespace()
        .filter_map(|word| word.chars().find(|c| c.is_alphanumeric()))
        .flat_map(char::to_uppercase);
    letters.by_ref().take(2).collect()
}

/// Shows the chat list in `window`. Call it on the UI thread.
pub fn apply_chats(window: &MainWindow, view: &ChatsView) {
    let rows: Vec<ChatItem> = view
        .rows
        .iter()
        .map(|row| {
            let image = row.avatar_path.as_deref().and_then(avatar);
            ChatItem {
                title: row.title.as_str().into(),
                preview: row.preview.as_str().into(),
                time: row.time.as_str().into(),
                unread: i32::try_from(row.unread).unwrap_or(i32::MAX),
                pinned: row.pinned,
                muted: row.muted,
                initials: initials(&row.title).into(),
                has_avatar: image.is_some(),
                avatar: image.unwrap_or_default(),
            }
        })
        .collect();
    let tabs: Vec<TabItem> = view
        .tabs
        .iter()
        .map(|tab| TabItem {
            name: tab.name.as_str().into(),
            selected: tab.selected,
        })
        .collect();
    let (status, error) = match &view.status {
        ListStatus::Loading => ("loading", ""),
        ListStatus::Ready => ("", ""),
        ListStatus::Empty => ("empty", ""),
        ListStatus::Failed(message) => ("", message.as_str()),
    };
    window.set_chats(ModelRc::new(VecModel::from(rows)));
    window.set_tabs(ModelRc::new(VecModel::from(tabs)));
    window.set_list_status(SharedString::from(status));
    window.set_list_error(error.into());
    window.set_offline(view.offline.as_deref().unwrap_or_default().into());
}

#[cfg(test)]
mod tests {
    use super::initials;

    #[test]
    fn initials_of_titles() {
        assert_eq!(initials("Иван Петров"), "ИП");
        assert_eq!(initials("telegram"), "T");
        assert_eq!(initials("  --  "), "");
        assert_eq!(initials("A B C"), "AB");
    }
}
