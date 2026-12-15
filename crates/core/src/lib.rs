//! Application state and business logic. Knows nothing about the UI and does
//! not call TDLib: it describes what to send and reacts to what came back.

mod auth;
mod chats;
mod encoding;
mod messages;
mod proxy;
mod wire;

pub use auth::{
    ApiCredentials, Auth, Command, Effect, InputError, Request, Screen, Step, TdState,
    normalize_phone,
};
pub use chats::{
    ChatKind, ChatRow, ChatStore, ChatsView, ListKey, ListStatus, TabView, content_text,
    message_time_text, parse_utc_offset, preview_text, time_text,
};
pub use encoding::base64_encode;
pub use messages::{MessageRow, MessageStore, MessagesView, prepare_text};
pub use proxy::{ProxyRow, ProxySpec, proxy_rows};
