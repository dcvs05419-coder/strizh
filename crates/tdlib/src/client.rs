//! A TDLib client: requests matched to answers by `@extra`, updates on a channel.
//!
//! `td_receive` runs on one dedicated thread for the whole process. Every
//! message carries `@client_id`, so the thread hands it to the right client.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

use crate::Error;

type Reply = Result<Value, Error>;
type PendingMap = HashMap<u64, oneshot::Sender<Reply>>;
type Registry = Mutex<HashMap<i32, Arc<Shared>>>;

struct Shared {
    id: i32,
    next_extra: AtomicU64,
    pending: Mutex<PendingMap>,
    updates: mpsc::UnboundedSender<Value>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

fn ensure_receiver() -> Result<(), Error> {
    static STARTED: Mutex<bool> = Mutex::new(false);
    let mut started = lock(&STARTED);
    if *started {
        return Ok(());
    }
    let receiver = tdlib_sys::Receiver::take().ok_or(Error::ReceiverTaken)?;
    std::thread::Builder::new()
        .name("td-receive".to_owned())
        .spawn(move || receive_loop(receiver))
        .map_err(|e| Error::Thread(e.to_string()))?;
    *started = true;
    Ok(())
}

fn receive_loop(mut receiver: tdlib_sys::Receiver) {
    loop {
        let Some(raw) = receiver.receive(Duration::from_secs(1)) else {
            continue;
        };
        match serde_json::from_str::<Value>(&raw) {
            Ok(value) => dispatch(value),
            // The text is not logged: it may contain user data.
            Err(_) => tracing::warn!("TDLib sent malformed JSON"),
        }
    }
}

fn dispatch(value: Value) {
    let Some(id) = value
        .get("@client_id")
        .and_then(Value::as_i64)
        .and_then(|id| i32::try_from(id).ok())
    else {
        return;
    };
    let shared = lock(registry()).get(&id).cloned();
    let Some(shared) = shared else {
        return;
    };

    if let Some(extra) = value.get("@extra").and_then(Value::as_u64) {
        let sender = lock(&shared.pending).remove(&extra);
        if let Some(sender) = sender {
            // The caller may have stopped waiting; that is fine.
            let _ = sender.send(into_reply(value));
        }
        return;
    }

    let closed = is_closed(&value);
    let _ = shared.updates.send(value);
    if closed {
        lock(registry()).remove(&id);
        // Dropping the senders wakes every waiter with `Error::Closed`.
        lock(&shared.pending).clear();
    }
}

fn is_closed(value: &Value) -> bool {
    value["@type"].as_str() == Some("updateAuthorizationState")
        && value["authorization_state"]["@type"].as_str() == Some("authorizationStateClosed")
}

fn into_reply(value: Value) -> Reply {
    if value["@type"].as_str() == Some("error") {
        return Err(Error::Td {
            code: value["code"].as_i64().unwrap_or_default(),
            message: value["message"].as_str().unwrap_or_default().to_owned(),
        });
    }
    Ok(value)
}

fn expect_ok(reply: &Value) -> Result<(), Error> {
    if reply["@type"].as_str() == Some("ok") {
        Ok(())
    } else {
        Err(Error::Unexpected { expected: "ok" })
    }
}

fn expect_type(reply: &Value, expected: &'static str) -> Result<(), Error> {
    if reply["@type"].as_str() == Some(expected) {
        Ok(())
    } else {
        Err(Error::Unexpected { expected })
    }
}

fn messages_of(reply: Value) -> Result<Vec<Value>, Error> {
    expect_type(&reply, "messages")?;
    // TDLib may put `null` in the list for messages it could not load.
    Ok(reply["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|message| message.is_object())
        .cloned()
        .collect())
}

fn chat_ids_of(reply: &Value) -> Result<Vec<i64>, Error> {
    expect_type(reply, "chats")?;
    Ok(reply["chat_ids"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_i64)
        .collect())
}

/// Values for `setTdlibParameters` (TDLib 1.8.70).
#[derive(Debug, Clone, Copy)]
pub struct Parameters<'a> {
    pub use_test_dc: bool,
    pub database_directory: &'a str,
    pub files_directory: &'a str,
    /// Base64 of the database encryption key.
    pub database_encryption_key: &'a str,
    pub api_id: i32,
    pub api_hash: &'a str,
    pub system_language_code: &'a str,
    pub device_model: &'a str,
    pub system_version: &'a str,
    pub application_version: &'a str,
}

/// One TDLib client instance. Cheap to clone; all clones share the instance.
#[derive(Clone)]
pub struct Client {
    shared: Arc<Shared>,
}

impl Client {
    /// Creates a client. Updates arrive on the returned channel; the channel
    /// ends after `authorizationStateClosed`.
    ///
    /// TDLib starts working only after the first request is sent.
    pub fn new() -> Result<(Self, mpsc::UnboundedReceiver<Value>), Error> {
        ensure_receiver()?;
        let id = tdlib_sys::create_client_id();
        let (updates, receiver) = mpsc::unbounded_channel();
        let shared = Arc::new(Shared {
            id,
            next_extra: AtomicU64::new(1),
            pending: Mutex::new(HashMap::new()),
            updates,
        });
        lock(registry()).insert(id, Arc::clone(&shared));
        Ok((Self { shared }, receiver))
    }

    /// Sends a request and waits for the answer with the same `@extra`.
    /// A TDLib `error` answer becomes [`Error::Td`].
    pub async fn request(&self, mut request: Value) -> Result<Value, Error> {
        if !lock(registry()).contains_key(&self.shared.id) {
            return Err(Error::Closed);
        }
        let extra = self.shared.next_extra.fetch_add(1, Ordering::Relaxed);
        request
            .as_object_mut()
            .ok_or(Error::Unexpected {
                expected: "a JSON object",
            })?
            .insert("@extra".to_owned(), Value::from(extra));

        let (sender, receiver) = oneshot::channel();
        lock(&self.shared.pending).insert(extra, sender);
        if let Err(error) = tdlib_sys::send(self.shared.id, &request.to_string()) {
            lock(&self.shared.pending).remove(&extra);
            return Err(error.into());
        }
        match receiver.await {
            Ok(reply) => reply,
            Err(_) => Err(Error::Closed),
        }
    }

    /// `getAuthorizationState`; also what makes TDLib start.
    pub async fn authorization_state(&self) -> Result<Value, Error> {
        self.request(json!({ "@type": "getAuthorizationState" }))
            .await
    }

    pub async fn set_tdlib_parameters(&self, parameters: &Parameters<'_>) -> Result<(), Error> {
        let reply = self
            .request(json!({
                "@type": "setTdlibParameters",
                "use_test_dc": parameters.use_test_dc,
                "database_directory": parameters.database_directory,
                "files_directory": parameters.files_directory,
                "database_encryption_key": parameters.database_encryption_key,
                "use_file_database": true,
                "use_chat_info_database": true,
                "use_message_database": true,
                "use_secret_chats": false,
                "api_id": parameters.api_id,
                "api_hash": parameters.api_hash,
                "system_language_code": parameters.system_language_code,
                "device_model": parameters.device_model,
                "system_version": parameters.system_version,
                "application_version": parameters.application_version,
            }))
            .await?;
        expect_ok(&reply)
    }

    pub async fn set_authentication_phone_number(&self, phone: &str) -> Result<(), Error> {
        let reply = self
            .request(json!({
                "@type": "setAuthenticationPhoneNumber",
                "phone_number": phone,
            }))
            .await?;
        expect_ok(&reply)
    }

    pub async fn check_authentication_code(&self, code: &str) -> Result<(), Error> {
        let reply = self
            .request(json!({ "@type": "checkAuthenticationCode", "code": code }))
            .await?;
        expect_ok(&reply)
    }

    pub async fn check_authentication_password(&self, password: &str) -> Result<(), Error> {
        let reply = self
            .request(json!({ "@type": "checkAuthenticationPassword", "password": password }))
            .await?;
        expect_ok(&reply)
    }

    pub async fn log_out(&self) -> Result<(), Error> {
        let reply = self.request(json!({ "@type": "logOut" })).await?;
        expect_ok(&reply)
    }

    /// Asks TDLib to flush and close. Wait for `authorizationStateClosed`
    /// on the updates channel before the process exits.
    pub async fn close(&self) -> Result<(), Error> {
        let reply = self.request(json!({ "@type": "close" })).await?;
        expect_ok(&reply)
    }

    /// Loads more chats of `list` (`loadChats`); the chats arrive as updates.
    ///
    /// `Ok(true)`: there may be more, call again. `Ok(false)`: TDLib answered
    /// 404, which means that every chat of the list has been loaded.
    pub async fn load_chats(&self, list: ChatList, limit: i32) -> Result<bool, Error> {
        match self
            .request(json!({
                "@type": "loadChats",
                "chat_list": list.to_json(),
                "limit": limit,
            }))
            .await
        {
            Ok(reply) => expect_ok(&reply).map(|()| true),
            Err(Error::Td { code: 404, .. }) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Starts a background download; completion arrives as `updateFile`.
    pub async fn download_file(&self, file_id: i32) -> Result<(), Error> {
        self.request(json!({
            "@type": "downloadFile",
            "file_id": file_id,
            "priority": 1,
            "offset": 0,
            "limit": 0,
            "synchronous": false,
        }))
        .await
        .map(|_| ())
    }

    /// Tells TDLib that the chat is on screen (`openChat`).
    pub async fn open_chat(&self, chat_id: i64) -> Result<(), Error> {
        let reply = self
            .request(json!({ "@type": "openChat", "chat_id": chat_id }))
            .await?;
        expect_ok(&reply)
    }

    pub async fn close_chat(&self, chat_id: i64) -> Result<(), Error> {
        let reply = self
            .request(json!({ "@type": "closeChat", "chat_id": chat_id }))
            .await?;
        expect_ok(&reply)
    }

    /// One page of history, newest first (`getChatHistory`). TDLib may
    /// return fewer messages than `limit`; an empty list means the end.
    pub async fn chat_history(
        &self,
        chat_id: i64,
        from_message_id: i64,
        limit: i32,
    ) -> Result<Vec<Value>, Error> {
        let reply = self
            .request(json!({
                "@type": "getChatHistory",
                "chat_id": chat_id,
                "from_message_id": from_message_id,
                "offset": 0,
                "limit": limit,
                "only_local": false,
            }))
            .await?;
        messages_of(reply)
    }

    /// Sends a plain text message (`sendMessage`). The message itself comes
    /// back as updates.
    pub async fn send_text(&self, chat_id: i64, text: &str) -> Result<(), Error> {
        let reply = self
            .request(json!({
                "@type": "sendMessage",
                "chat_id": chat_id,
                "input_message_content": {
                    "@type": "inputMessageText",
                    "text": { "@type": "formattedText", "text": text },
                },
            }))
            .await?;
        expect_type(&reply, "message")
    }

    /// Marks messages as read (`viewMessages`).
    pub async fn view_messages(&self, chat_id: i64, message_ids: &[i64]) -> Result<(), Error> {
        let reply = self
            .request(json!({
                "@type": "viewMessages",
                "chat_id": chat_id,
                "message_ids": message_ids,
                "source": { "@type": "messageSourceChatHistory" },
                "force_read": false,
            }))
            .await?;
        expect_ok(&reply)
    }

    /// Known chats matching the query; works offline (`searchChats`).
    pub async fn search_chats(&self, query: &str, limit: i32) -> Result<Vec<i64>, Error> {
        let reply = self
            .request(json!({ "@type": "searchChats", "query": query, "limit": limit }))
            .await?;
        chat_ids_of(&reply)
    }

    /// Public chats and channels by name or `@username` (`searchPublicChats`).
    pub async fn search_public_chats(&self, query: &str) -> Result<Vec<i64>, Error> {
        let reply = self
            .request(json!({ "@type": "searchPublicChats", "query": query }))
            .await?;
        chat_ids_of(&reply)
    }

    /// Ids of contacts matching the query (`searchContacts`).
    pub async fn search_contacts(&self, query: &str, limit: i32) -> Result<Vec<i64>, Error> {
        let reply = self
            .request(json!({ "@type": "searchContacts", "query": query, "limit": limit }))
            .await?;
        expect_type(&reply, "users")?;
        Ok(reply["user_ids"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_i64)
            .collect())
    }

    /// The private chat with a user (`createPrivateChat`); returns its id.
    pub async fn private_chat(&self, user_id: i64) -> Result<i64, Error> {
        let reply = self
            .request(json!({
                "@type": "createPrivateChat",
                "user_id": user_id,
                "force": false,
            }))
            .await?;
        reply["id"]
            .as_i64()
            .ok_or(Error::Unexpected { expected: "chat" })
    }

    /// The `proxy` object of a proxy link (`getInternalLinkType`).
    pub async fn proxy_from_link(&self, link: &str) -> Result<Value, Error> {
        let reply = self
            .request(json!({ "@type": "getInternalLinkType", "link": link }))
            .await?;
        if reply["@type"].as_str() != Some("internalLinkTypeProxy") {
            return Err(Error::Unexpected {
                expected: "internalLinkTypeProxy",
            });
        }
        match reply.get("proxy") {
            Some(proxy) if proxy.is_object() => Ok(proxy.clone()),
            _ => Err(Error::Unexpected {
                expected: "a supported proxy",
            }),
        }
    }

    /// Adds a proxy and switches to it (`addProxy`).
    pub async fn add_proxy(&self, proxy: Value) -> Result<(), Error> {
        let reply = self
            .request(json!({
                "@type": "addProxy",
                "proxy": proxy,
                "enable": true,
                "comment": "",
            }))
            .await?;
        expect_type(&reply, "addedProxy")
    }

    pub async fn enable_proxy(&self, proxy_id: i32) -> Result<(), Error> {
        let reply = self
            .request(json!({ "@type": "enableProxy", "proxy_id": proxy_id }))
            .await?;
        expect_ok(&reply)
    }

    pub async fn disable_proxy(&self) -> Result<(), Error> {
        let reply = self.request(json!({ "@type": "disableProxy" })).await?;
        expect_ok(&reply)
    }

    pub async fn remove_proxy(&self, proxy_id: i32) -> Result<(), Error> {
        let reply = self
            .request(json!({ "@type": "removeProxy", "proxy_id": proxy_id }))
            .await?;
        expect_ok(&reply)
    }

    /// The saved proxies (`getProxies`), as the raw `addedProxies` object.
    pub async fn proxies(&self) -> Result<Value, Error> {
        let reply = self.request(json!({ "@type": "getProxies" })).await?;
        expect_type(&reply, "addedProxies")?;
        Ok(reply)
    }
}

/// A chat list for `loadChats`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatList {
    Main,
    Folder(i32),
}

impl ChatList {
    fn to_json(self) -> Value {
        match self {
            Self::Main => json!({ "@type": "chatListMain" }),
            Self::Folder(id) => json!({ "@type": "chatListFolder", "chat_folder_id": id }),
        }
    }
}
