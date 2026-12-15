//! Slint markup and view models. Never calls TDLib.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;

use slint::{Image, ModelRc, SharedString, VecModel};
use tg_core::{ChatsView, Command, ListStatus, MessagesView, ProxyRow, Screen, Step};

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
    let handler = Rc::clone(&send);
    window.on_retry_chats(move || handler(Command::RetryChats));
    let handler = Rc::clone(&send);
    window.on_open_chat(move |index| {
        handler(Command::OpenRow(usize::try_from(index).unwrap_or(0)));
    });
    let handler = Rc::clone(&send);
    window.on_close_chat(move || handler(Command::CloseChat));
    let handler = Rc::clone(&send);
    window.on_load_older(move || handler(Command::LoadOlder));
    let handler = Rc::clone(&send);
    window.on_send_message(move |text| handler(Command::SendMessage(text.to_string())));
    let handler = Rc::clone(&send);
    window.on_search_changed(move |text| handler(Command::Search(text.to_string())));
    let handler = Rc::clone(&send);
    window.on_proxy_refresh(move || handler(Command::RefreshProxies));
    let handler = Rc::clone(&send);
    window.on_add_proxy(move |server, port, secret, login, password| {
        handler(Command::AddProxy {
            server: server.to_string(),
            port: port.to_string(),
            secret: secret.to_string(),
            login: login.to_string(),
            password: password.to_string(),
        });
    });
    let handler = Rc::clone(&send);
    window.on_add_proxy_link(move |link| handler(Command::AddProxyLink(link.to_string())));
    let handler = Rc::clone(&send);
    window.on_enable_proxy(move |id| handler(Command::EnableProxy(id)));
    let handler = Rc::clone(&send);
    window.on_disable_proxy(move || handler(Command::DisableProxy));
    let handler = send;
    window.on_remove_proxy(move |id| handler(Command::RemoveProxy(id)));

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
    window.set_searching(view.searching);
}

/// What the conversation looked like at the last redraw.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Shown {
    chat_id: i64,
    first: i64,
    last: i64,
    len: usize,
}

/// How the scroll position must change after a redraw (see `MessageList`).
#[derive(Debug, PartialEq, Eq)]
enum Scroll {
    Keep,
    Bottom,
    HoldPosition,
}

fn scroll_after(before: Shown, now: Shown, at_bottom: bool, last_is_ours: bool) -> Scroll {
    if before.chat_id != now.chat_id || before.len == 0 {
        Scroll::Bottom
    } else if now.first != before.first && now.last == before.last {
        Scroll::HoldPosition
    } else if (now.last != before.last || now.len != before.len) && (at_bottom || last_is_ours) {
        Scroll::Bottom
    } else {
        Scroll::Keep
    }
}

thread_local! {
    static SHOWN: Cell<Shown> = Cell::new(Shown::default());
}

/// Shows the open conversation, or hides it for `None`. UI thread only.
pub fn apply_messages(window: &MainWindow, view: Option<&MessagesView>) {
    let Some(view) = view else {
        SHOWN.with(|shown| shown.set(Shown::default()));
        window.set_chat_open(false);
        window.set_messages(ModelRc::new(VecModel::<MessageItem>::default()));
        return;
    };
    let now = Shown {
        chat_id: view.chat_id,
        first: view.rows.first().map_or(0, |row| row.id),
        last: view.rows.last().map_or(0, |row| row.id),
        len: view.rows.len(),
    };
    let before = SHOWN.with(Cell::get);
    let last_is_ours = view.rows.last().is_some_and(|row| row.outgoing);
    let mode = match scroll_after(before, now, window.get_at_bottom(), last_is_ours) {
        Scroll::Keep => 0,
        Scroll::Bottom => 1,
        Scroll::HoldPosition => 2,
    };
    SHOWN.with(|shown| shown.set(now));
    let rows: Vec<MessageItem> = view
        .rows
        .iter()
        .map(|row| MessageItem {
            sender: row.sender.as_str().into(),
            text: row.text.as_str().into(),
            time: row.time.as_str().into(),
            outgoing: row.outgoing,
            status: row.status.as_str().into(),
            failed: row.failed,
            chars: i32::try_from(row.longest_line).unwrap_or(80),
        })
        .collect();
    window.set_chat_title(view.title.as_str().into());
    window.set_can_load_older(view.can_load_older);
    window.set_chat_loading(view.loading);
    window.set_chat_error(view.error.as_str().into());
    window.set_can_send(view.can_send);
    window.set_scroll_mode(mode);
    window.set_messages(ModelRc::new(VecModel::from(rows)));
    window.set_chat_open(true);
}

/// Tells the input line that its text was accepted and can be cleared.
pub fn message_accepted(window: &MainWindow) {
    window.set_send_ok(window.get_send_ok().wrapping_add(1));
}

/// Shows the proxy list, or the reason it could not be read. UI thread only.
pub fn apply_proxies(window: &MainWindow, result: &Result<Vec<ProxyRow>, String>) {
    match result {
        Ok(rows) => {
            let items: Vec<ProxyItem> = rows
                .iter()
                .map(|row| ProxyItem {
                    id: row.id,
                    title: row.title.as_str().into(),
                    kind: row.kind.as_str().into(),
                    enabled: row.enabled,
                })
                .collect();
            window.set_proxies(ModelRc::new(VecModel::from(items)));
            window.set_proxy_error("".into());
        }
        Err(message) => window.set_proxy_error(message.as_str().into()),
    }
    window.set_proxy_busy(false);
}

/// Marks the proxy screen as working; the answer comes through `apply_proxies`.
pub fn proxy_busy(window: &MainWindow) {
    window.set_proxy_busy(true);
}

#[cfg(test)]
mod tests {
    use super::{Scroll, Shown, initials, scroll_after};

    fn shown(chat_id: i64, first: i64, last: i64, len: usize) -> Shown {
        Shown {
            chat_id,
            first,
            last,
            len,
        }
    }

    #[test]
    fn scrolling_rules() {
        let base = shown(1, 10, 20, 5);
        assert_eq!(
            scroll_after(Shown::default(), base, false, false),
            Scroll::Bottom
        );
        assert_eq!(
            scroll_after(base, shown(2, 10, 20, 5), false, false),
            Scroll::Bottom
        );
        assert_eq!(
            scroll_after(base, shown(1, 1, 20, 9), false, false),
            Scroll::HoldPosition
        );
        assert_eq!(
            scroll_after(base, shown(1, 10, 30, 6), true, false),
            Scroll::Bottom
        );
        assert_eq!(
            scroll_after(base, shown(1, 10, 30, 6), false, true),
            Scroll::Bottom
        );
        assert_eq!(
            scroll_after(base, shown(1, 10, 30, 6), false, false),
            Scroll::Keep
        );
        assert_eq!(scroll_after(base, base, true, false), Scroll::Keep);
    }

    #[test]
    fn initials_of_titles() {
        assert_eq!(initials("Иван Петров"), "ИП");
        assert_eq!(initials("telegram"), "T");
        assert_eq!(initials("  --  "), "");
        assert_eq!(initials("A B C"), "AB");
    }
}
