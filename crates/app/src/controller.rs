//! Connects the UI, the login state machine and TDLib. Runs on tokio, so the
//! UI thread never waits for the network.

use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::Value;
use tg_core::{
    Auth, ChatStore, ChatsView, Command, Effect, ListKey, MessageStore, MessagesView, ProxyRow,
    ProxySpec, Request, Screen, Step, TdState, prepare_text, proxy_rows,
};
use tokio::sync::{mpsc, oneshot};

use crate::storage::Storage;

/// Results coming back from background tasks.
enum Done {
    State(Value),
    Failed(i64, String),
    Cooldown,
    Chats(ListKey, Result<(), String>),
    History(i64, Result<(Vec<Value>, bool), String>),
    SendFailed(String),
    Search { seq: u64, ids: Vec<i64>, more: bool },
    Proxies(Result<Vec<ProxyRow>, String>),
}

/// Waits after the last keystroke before asking the server.
const SEARCH_DELAY: Duration = Duration::from_millis(350);
/// Public search needs a few letters to give anything useful.
const PUBLIC_SEARCH_MIN_CHARS: usize = 3;

/// Everything about the signed-in session that the UI shows.
struct Session {
    client: tdlib::Client,
    done: mpsc::UnboundedSender<Done>,
    window: Window,
    chats: ChatStore,
    messages: MessageStore,
    /// Chat ids of the rows on screen, to resolve a tap.
    rows: Vec<i64>,
    search_latest: Arc<AtomicU64>,
    dirty: bool,
    messages_dirty: bool,
}

impl Session {
    fn update(&mut self, update: &Value) {
        let changed = self.chats.apply(update);
        self.dirty |= changed;
        self.messages_dirty |=
            self.messages.apply(update) || (changed && self.messages.chat_id().is_some());
    }

    fn command(&mut self, command: Command) {
        match command {
            Command::SelectTab(index) => self.dirty |= self.chats.select(index),
            Command::RetryChats => {
                self.chats.retry();
                self.dirty = true;
            }
            Command::OpenRow(index) => {
                if let Some(&chat_id) = self.rows.get(index) {
                    self.open_chat(chat_id);
                }
            }
            Command::CloseChat => self.close_chat(),
            Command::LoadOlder => self.load_history(),
            Command::SendMessage(text) => self.send(&text),
            Command::Search(query) => {
                let seq = self.search_latest.fetch_add(1, Ordering::SeqCst) + 1;
                self.chats.set_query(&query, seq);
                self.dirty = true;
                if !query.trim().is_empty() {
                    spawn_search(
                        &self.client,
                        query.trim().to_owned(),
                        seq,
                        &self.search_latest,
                        &self.done,
                    );
                }
            }
            Command::RefreshProxies => self.proxy(ProxyAction::Refresh),
            Command::AddProxy {
                server,
                port,
                secret,
                login,
                password,
            } => match ProxySpec::from_form(&server, &port, &secret, &login, &password) {
                Ok(spec) => self.proxy(ProxyAction::Add(spec.to_json())),
                Err(message) => {
                    let _ = self.done.send(Done::Proxies(Err(message)));
                }
            },
            Command::AddProxyLink(link) => {
                let link = link.trim().to_owned();
                if link.is_empty() {
                    let _ = self
                        .done
                        .send(Done::Proxies(Err("Вставьте ссылку на прокси.".to_owned())));
                } else {
                    self.proxy(ProxyAction::AddLink(link));
                }
            }
            Command::EnableProxy(id) => self.proxy(ProxyAction::Enable(id)),
            Command::DisableProxy => self.proxy(ProxyAction::Disable),
            Command::RemoveProxy(id) => self.proxy(ProxyAction::Remove(id)),
            _ => {}
        }
    }

    fn open_chat(&mut self, chat_id: i64) {
        if self.messages.chat_id().is_some() {
            return;
        }
        self.messages.open(chat_id);
        let client = self.client.clone();
        tokio::spawn(async move {
            if let Err(error) = client.open_chat(chat_id).await {
                tracing::debug!(%error, "openChat failed");
            }
        });
        self.load_history();
        self.messages_dirty = true;
    }

    fn close_chat(&mut self) {
        let Some(chat_id) = self.messages.chat_id() else {
            return;
        };
        self.messages.close();
        let client = self.client.clone();
        tokio::spawn(async move {
            if let Err(error) = client.close_chat(chat_id).await {
                tracing::debug!(%error, "closeChat failed");
            }
        });
        let _ = self
            .window
            .upgrade_in_event_loop(|window| ui::apply_messages(&window, None));
    }

    fn load_history(&mut self) {
        let Some(chat_id) = self.messages.chat_id() else {
            return;
        };
        if let Some(from) = self.messages.begin_load() {
            spawn_history(&self.client, chat_id, from, &self.done);
            self.messages_dirty = true;
        }
    }

    fn send(&mut self, text: &str) {
        let Some(chat_id) = self.messages.chat_id() else {
            return;
        };
        match prepare_text(text) {
            Ok(None) => {}
            Err(message) => {
                self.messages.set_error(message);
                self.messages_dirty = true;
            }
            Ok(Some(text)) => {
                self.messages.clear_error();
                self.messages_dirty = true;
                let _ = self
                    .window
                    .upgrade_in_event_loop(|window| ui::message_accepted(&window));
                let client = self.client.clone();
                let done = self.done.clone();
                tokio::spawn(async move {
                    if let Err(error) = client.send_text(chat_id, &text).await {
                        let (code, _) = describe(&error);
                        tracing::warn!(code, "sending failed");
                        let _ = done.send(Done::SendFailed(
                            "Не удалось отправить сообщение.".to_owned(),
                        ));
                    }
                });
            }
        }
    }

    fn proxy(&mut self, action: ProxyAction) {
        let _ = self
            .window
            .upgrade_in_event_loop(|window| ui::proxy_busy(&window));
        spawn_proxy(&self.client, action, &self.done);
    }

    fn finished(&mut self, done: Done) {
        match done {
            Done::Chats(key, result) => {
                self.chats.finish_load(key, result);
                self.dirty = true;
            }
            Done::History(chat_id, result) => {
                self.messages.finish_load(chat_id, result);
                self.messages_dirty = true;
            }
            Done::SendFailed(message) => {
                self.messages.set_error(message);
                self.messages_dirty = true;
            }
            Done::Search { seq, ids, more } => {
                self.dirty |= self.chats.finish_search(seq, ids, more);
            }
            Done::Proxies(result) => {
                let _ = self
                    .window
                    .upgrade_in_event_loop(move |window| ui::apply_proxies(&window, &result));
            }
            Done::State(_) | Done::Failed(..) | Done::Cooldown => {}
        }
    }

    /// Redraws what changed and reports newly seen messages as read.
    fn flush(&mut self, utc_offset: i32) {
        let now = now();
        if self.dirty {
            self.dirty = false;
            for file_id in self.chats.take_downloads(AVATARS_PER_VIEW) {
                spawn_download(&self.client, file_id);
            }
            let view = self.chats.view(now, utc_offset);
            self.rows = view.rows.iter().map(|row| row.id).collect();
            render_chats(&self.window, view);
        }
        if self.messages_dirty {
            self.messages_dirty = false;
            if let Some(view) = self.messages.view(&self.chats, now, utc_offset) {
                render_messages(&self.window, view);
            }
            if let Some((chat_id, ids)) = self.messages.take_unviewed() {
                let client = self.client.clone();
                tokio::spawn(async move {
                    if let Err(error) = client.view_messages(chat_id, &ids).await {
                        tracing::debug!(%error, "viewMessages failed");
                    }
                });
            }
        }
    }
}

type Window = slint::Weak<ui::MainWindow>;

/// Only the first rows get an avatar download; the list is not scroll-aware yet.
const AVATARS_PER_VIEW: usize = 60;

/// Runs until the window is closed and TDLib has shut down, or the UI is gone.
///
/// One loop iteration is one TDLib client: after a logout TDLib closes the
/// client, so a new one is created for the next login.
pub async fn run(
    storage: Storage,
    window: Window,
    mut commands: mpsc::UnboundedReceiver<Command>,
    mut shutdown: oneshot::Receiver<()>,
    utc_offset: i32,
) {
    let mut closing = false;
    loop {
        let mut auth = Auth::new(storage.load_credentials());
        let (client, mut updates) = match tdlib::Client::new() {
            Ok(pair) => pair,
            Err(error) => {
                tracing::error!(%error, "cannot create the TDLib client");
                render(&window, failure_screen("Не удалось запустить TDLib"));
                return;
            }
        };
        let (done_tx, mut done_rx) = mpsc::unbounded_channel::<Done>();
        let mut session = Session {
            client: client.clone(),
            done: done_tx.clone(),
            window: window.clone(),
            chats: ChatStore::new(),
            messages: MessageStore::new(),
            rows: Vec::new(),
            search_latest: Arc::new(AtomicU64::new(0)),
            dirty: false,
            messages_dirty: false,
        };
        // Updates can come in thousands; the list is redrawn at most this often.
        let mut tick = tokio::time::interval(Duration::from_millis(150));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        spawn_start(&client, &done_tx);
        render(&window, auth.screen());

        let stop = loop {
            let mut flush = false;
            let effects = tokio::select! {
                update = updates.recv() => match update {
                    Some(value) => {
                        session.update(&value);
                        match TdState::from_json(&value) {
                            Some(state) => {
                                tracing::info!(state = ?state, "authorization state");
                                if state == TdState::Closed {
                                    break closing;
                                }
                                auth.on_state(state)
                            }
                            None => Vec::new(),
                        }
                    }
                    None => break closing,
                },
                command = commands.recv() => match command {
                    Some(command) if command.is_app_level() => {
                        tracing::debug!(command = ?command, "command");
                        session.command(command);
                        Vec::new()
                    }
                    Some(command) => {
                        tracing::debug!(command = ?command, "command");
                        auth.on_command(command)
                    }
                    None => break true,
                },
                _ = tick.tick(), if session.dirty || session.messages_dirty => {
                    flush = true;
                    Vec::new()
                },
                done = done_rx.recv() => match done {
                    Some(Done::State(value)) => match TdState::from_json(&value) {
                        Some(state) => auth.on_state(state),
                        None => Vec::new(),
                    },
                    Some(Done::Failed(code, message)) => {
                        tracing::warn!(code, "request failed");
                        auth.on_failure(code, &message)
                    }
                    Some(Done::Cooldown) => auth.on_command(Command::CooldownElapsed),
                    Some(other) => {
                        session.finished(other);
                        Vec::new()
                    }
                    None => break true,
                },
                _ = &mut shutdown, if !closing => {
                    closing = true;
                    spawn_close(&client);
                    Vec::new()
                }
            };
            apply_effects(effects, &client, &storage, &done_tx);
            let screen = auth.screen();
            if matches!(screen.step, Step::LoggedIn) {
                if let Some(key) = session.chats.next_load() {
                    spawn_load(&client, key, &done_tx);
                    session.dirty = true;
                }
                if flush {
                    session.flush(utc_offset);
                }
            }
            render(&window, screen);
        };
        if stop {
            return;
        }
    }
}

fn render(window: &Window, screen: Screen) {
    // If the window is already gone there is nobody to show it to.
    let _ = window.upgrade_in_event_loop(move |window| ui::apply(&window, &screen));
}

fn render_chats(window: &Window, view: ChatsView) {
    // If the window is already gone there is nobody to show it to.
    let _ = window.upgrade_in_event_loop(move |window| ui::apply_chats(&window, &view));
}

fn render_messages(window: &Window, view: MessagesView) {
    // If the window is already gone there is nobody to show it to.
    let _ = window.upgrade_in_event_loop(move |window| ui::apply_messages(&window, Some(&view)));
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| i64::try_from(elapsed.as_secs()).ok())
        .unwrap_or(0)
}

/// Loads a chat list page by page until TDLib says it is complete.
/// A failure (including FLOOD_WAIT) stops here; the user retries by hand.
fn spawn_load(client: &tdlib::Client, key: ListKey, done: &mpsc::UnboundedSender<Done>) {
    let client = client.clone();
    let done = done.clone();
    let list = match key {
        ListKey::Main => tdlib::ChatList::Main,
        ListKey::Folder(id) => tdlib::ChatList::Folder(id),
    };
    tokio::spawn(async move {
        let result = loop {
            match client.load_chats(list, 50).await {
                Ok(true) => {}
                Ok(false) => break Ok(()),
                Err(error) => {
                    let (code, message) = describe(&error);
                    tracing::warn!(code, "loading chats failed");
                    break Err(format!(
                        "Не удалось загрузить чаты ({message}). Попробуй ещё раз позже."
                    ));
                }
            }
        };
        let _ = done.send(Done::Chats(key, result));
    });
}

/// Loads one screenful of history. TDLib may answer with fewer messages than
/// asked for, so it is asked again until there are enough or nothing is left.
fn spawn_history(
    client: &tdlib::Client,
    chat_id: i64,
    from: i64,
    done: &mpsc::UnboundedSender<Done>,
) {
    let client = client.clone();
    let done = done.clone();
    tokio::spawn(async move {
        let result = fetch_history(&client, chat_id, from).await;
        let _ = done.send(Done::History(chat_id, result));
    });
}

async fn fetch_history(
    client: &tdlib::Client,
    chat_id: i64,
    from: i64,
) -> Result<(Vec<Value>, bool), String> {
    const WANTED: usize = 30;
    const MAX_REQUESTS: usize = 6;
    let mut collected: Vec<Value> = Vec::new();
    let mut cursor = from;
    for _ in 0..MAX_REQUESTS {
        let page = match client.chat_history(chat_id, cursor, 50).await {
            Ok(page) => page,
            Err(error) => {
                let (code, _) = describe(&error);
                tracing::warn!(code, "loading history failed");
                if collected.is_empty() {
                    return Err(
                        "Не удалось загрузить сообщения. Проверьте соединение или прокси."
                            .to_owned(),
                    );
                }
                return Ok((collected, false));
            }
        };
        // The anchor message itself comes back with a non-zero `from`.
        let fresh: Vec<Value> = page
            .into_iter()
            .filter(|message| message["id"].as_i64() != Some(cursor))
            .collect();
        let Some(oldest) = fresh.iter().filter_map(|m| m["id"].as_i64()).min() else {
            return Ok((collected, true));
        };
        cursor = oldest;
        collected.extend(fresh);
        if collected.len() >= WANTED {
            break;
        }
    }
    Ok((collected, false))
}

/// Looks for chats, contacts and public channels. Results are sent in
/// stages, so known chats show up at once and the server answers follow.
fn spawn_search(
    client: &tdlib::Client,
    query: String,
    seq: u64,
    latest: &Arc<AtomicU64>,
    done: &mpsc::UnboundedSender<Done>,
) {
    let client = client.clone();
    let latest = Arc::clone(latest);
    let done = done.clone();
    tokio::spawn(async move {
        tokio::time::sleep(SEARCH_DELAY).await;
        let stale = || latest.load(Ordering::SeqCst) != seq;
        if stale() {
            return;
        }
        let mut ids: Vec<i64> = Vec::new();
        let report = |ids: &[i64], more: bool| {
            let _ = done.send(Done::Search {
                seq,
                ids: ids.to_vec(),
                more,
            });
        };

        match client.search_chats(&query, 30).await {
            Ok(found) => merge(&mut ids, found),
            Err(error) => tracing::debug!(code = describe(&error).0, "chat search failed"),
        }
        report(&ids, true);

        match client.search_contacts(&query, 20).await {
            Ok(users) => {
                for user_id in users {
                    if stale() {
                        return;
                    }
                    match client.private_chat(user_id).await {
                        Ok(chat_id) => merge(&mut ids, vec![chat_id]),
                        Err(error) => {
                            tracing::debug!(code = describe(&error).0, "private chat failed");
                        }
                    }
                }
            }
            Err(error) => tracing::debug!(code = describe(&error).0, "contact search failed"),
        }
        report(&ids, true);

        let public = query.trim_start_matches('@');
        if public.chars().count() >= PUBLIC_SEARCH_MIN_CHARS && !stale() {
            match client.search_public_chats(public).await {
                Ok(found) => merge(&mut ids, found),
                Err(error) => {
                    tracing::debug!(code = describe(&error).0, "public search failed");
                }
            }
        }
        report(&ids, false);
    });
}

fn merge(ids: &mut Vec<i64>, found: Vec<i64>) {
    for id in found {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
}

enum ProxyAction {
    Refresh,
    Add(Value),
    AddLink(String),
    Enable(i32),
    Disable,
    Remove(i32),
}

fn spawn_proxy(client: &tdlib::Client, action: ProxyAction, done: &mpsc::UnboundedSender<Done>) {
    let client = client.clone();
    let done = done.clone();
    tokio::spawn(async move {
        let outcome = match action {
            ProxyAction::Refresh => Ok(()),
            ProxyAction::Add(proxy) => client.add_proxy(proxy).await,
            ProxyAction::AddLink(link) => match client.proxy_from_link(&link).await {
                Ok(proxy) => client.add_proxy(proxy).await,
                Err(error) => Err(error),
            },
            ProxyAction::Enable(id) => client.enable_proxy(id).await,
            ProxyAction::Disable => client.disable_proxy().await,
            ProxyAction::Remove(id) => client.remove_proxy(id).await,
        };
        let result = match outcome {
            Ok(()) => client.proxies().await.map(|reply| proxy_rows(&reply)),
            Err(error) => Err(error),
        };
        let result = result.map_err(|error| {
            let (code, _) = describe(&error);
            tracing::warn!(code, "proxy request failed");
            match error {
                tdlib::Error::Unexpected { .. } => {
                    "Не удалось разобрать ссылку: это не ссылка на поддерживаемый прокси."
                        .to_owned()
                }
                tdlib::Error::Td { code: 404, .. } => "Это не ссылка Telegram.".to_owned(),
                _ => "Не удалось выполнить действие с прокси.".to_owned(),
            }
        });
        let _ = done.send(Done::Proxies(result));
    });
}

fn spawn_download(client: &tdlib::Client, file_id: i32) {
    let client = client.clone();
    tokio::spawn(async move {
        if let Err(error) = client.download_file(file_id).await {
            tracing::debug!(%error, "avatar download failed");
        }
    });
}

fn failure_screen(text: &str) -> Screen {
    Screen {
        step: tg_core::Step::Message(text.to_owned()),
        error: None,
        busy: false,
    }
}

fn apply_effects(
    effects: Vec<Effect>,
    client: &tdlib::Client,
    storage: &Storage,
    done: &mpsc::UnboundedSender<Done>,
) {
    for effect in effects {
        match effect {
            Effect::Send(request) => {
                spawn_request(client.clone(), storage.clone(), request, done.clone());
            }
            Effect::SaveCredentials(credentials) => {
                if let Err(error) = storage.save_credentials(&credentials) {
                    tracing::error!(%error, "cannot save the API keys");
                }
            }
            Effect::ForgetCredentials => storage.forget_credentials(),
            Effect::Wait(seconds) => {
                let done = done.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_secs(u64::from(seconds))).await;
                    let _ = done.send(Done::Cooldown);
                });
            }
        }
    }
}

fn spawn_start(client: &tdlib::Client, done: &mpsc::UnboundedSender<Done>) {
    let client = client.clone();
    let done = done.clone();
    tokio::spawn(async move {
        let message = match client.authorization_state().await {
            Ok(value) => Done::State(value),
            Err(error) => {
                let (code, message) = describe(&error);
                Done::Failed(code, message)
            }
        };
        let _ = done.send(message);
    });
}

fn spawn_close(client: &tdlib::Client) {
    let client = client.clone();
    tokio::spawn(async move {
        if let Err(error) = client.close().await {
            tracing::warn!(%error, "close request failed");
        }
    });
}

fn spawn_request(
    client: tdlib::Client,
    storage: Storage,
    request: Request,
    done: mpsc::UnboundedSender<Done>,
) {
    tokio::spawn(async move {
        if let Err((code, message)) = execute(&client, &storage, request).await {
            let _ = done.send(Done::Failed(code, message));
        }
    });
}

async fn execute(
    client: &tdlib::Client,
    storage: &Storage,
    request: Request,
) -> Result<(), (i64, String)> {
    let outcome = match request {
        Request::SetParameters(credentials) => {
            let key = storage.database_key().map_err(local_failure)?;
            let dirs = storage
                .dirs(credentials.use_test_dc())
                .map_err(local_failure)?;
            let database = dirs.database.to_string_lossy();
            let files = dirs.files.to_string_lossy();
            client
                .set_tdlib_parameters(&tdlib::Parameters {
                    use_test_dc: credentials.use_test_dc(),
                    database_directory: &database,
                    files_directory: &files,
                    database_encryption_key: &key,
                    api_id: credentials.api_id(),
                    api_hash: credentials.api_hash(),
                    system_language_code: "ru",
                    device_model: "Android",
                    system_version: "Android",
                    application_version: env!("CARGO_PKG_VERSION"),
                })
                .await
        }
        Request::SetPhone(phone) => client.set_authentication_phone_number(&phone).await,
        Request::CheckCode(code) => client.check_authentication_code(&code).await,
        Request::CheckPassword(password) => client.check_authentication_password(&password).await,
        Request::LogOut => client.log_out().await,
        Request::Close => client.close().await,
    };
    outcome.map_err(|error| describe(&error))
}

fn local_failure(error: io::Error) -> (i64, String) {
    tracing::error!(%error, "storage error");
    (0, "LOCAL_STORAGE".to_owned())
}

/// Code and message for the state machine. Text from TDLib's `error` is kept.
fn describe(error: &tdlib::Error) -> (i64, String) {
    match error {
        tdlib::Error::Td { code, message } => (*code, message.clone()),
        tdlib::Error::Closed => (0, "CLIENT_CLOSED".to_owned()),
        other => (0, other.to_string()),
    }
}
