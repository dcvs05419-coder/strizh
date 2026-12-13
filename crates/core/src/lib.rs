//! Application state and business logic. Knows nothing about the UI and does
//! not call TDLib: it describes what to send and reacts to what came back.

mod auth;
mod encoding;
mod wire;

pub use auth::{
    ApiCredentials, Auth, Command, Effect, InputError, Request, Screen, Step, TdState,
    normalize_phone,
};
pub use encoding::base64_encode;
