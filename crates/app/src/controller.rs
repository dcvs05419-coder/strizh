//! Connects the UI, the login state machine and TDLib. Runs on tokio, so the
//! UI thread never waits for the network.

use std::io;
use std::time::Duration;

use serde_json::Value;
use tg_core::{
    Auth, ChatStore, ChatsView, Command, Effect, ListKey, Request, Screen, Step, TdState,
};
use tokio::sync::{mpsc, oneshot};

use crate::storage::Storage;

/// Results coming back from background tasks.
enum Done {
    State(Value),
    Failed(i64, String),
    Cooldown,
    Chats(ListKey, Result<(), String>),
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
        let mut chats = ChatStore::new();
        let mut dirty = false;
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
                        dirty |= chats.apply(&value);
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
                    Some(Command::SelectTab(index)) => {
                        dirty |= chats.select(index);
                        Vec::new()
                    }
                    Some(Command::RetryChats) => {
                        chats.retry();
                        dirty = true;
                        Vec::new()
                    }
                    Some(command) => {
                        tracing::debug!(command = ?command, "command");
                        auth.on_command(command)
                    }
                    None => break true,
                },
                _ = tick.tick(), if dirty => {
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
                    Some(Done::Chats(key, result)) => {
                        chats.finish_load(key, result);
                        dirty = true;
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
                if let Some(key) = chats.next_load() {
                    spawn_load(&client, key, &done_tx);
                    dirty = true;
                }
                if flush {
                    dirty = false;
                    for file_id in chats.take_downloads(AVATARS_PER_VIEW) {
                        spawn_download(&client, file_id);
                    }
                    render_chats(&window, chats.view(now(), utc_offset));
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
