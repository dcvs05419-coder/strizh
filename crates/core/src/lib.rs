//! Application state and business logic. Knows nothing about the UI and does
//! not call TDLib: it describes what to send and reacts to what came back.

mod auth;
mod chats;
mod encoding;
mod wire;

pub use auth::{
    ApiCredentials, Auth, Command, Effect, InputError, Request, Screen, Step, TdState,
    normalize_phone,
};
pub use chats::{
    ChatRow, ChatStore, ChatsView, ListKey, ListStatus, TabView, parse_utc_offset, preview_text,
    time_text,
};
pub use encoding::base64_encode;
