//! Typed wrapper over the TDLib JSON interface.
//!
//! Names of methods and fields follow `td_api.tl` of TDLib 1.8.70.

use serde_json::{Value, json};

mod client;

pub use client::{ChatList, Client, Parameters};

/// Failure of a synchronous TDLib request.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("request contains an interior NUL byte")]
    InteriorNul(#[from] std::ffi::NulError),
    #[error("TDLib returned no response")]
    NoResponse,
    #[error("TDLib returned malformed JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("TDLib error {code}: {message}")]
    Td { code: i64, message: String },
    #[error("unexpected TDLib response, expected {expected}")]
    Unexpected { expected: &'static str },
    #[error("the TDLib client is closed")]
    Closed,
    #[error("the TDLib receiver was already started")]
    ReceiverTaken,
    #[error("cannot start the receiver thread: {0}")]
    Thread(String),
}

/// Limits TDLib's own log, which would otherwise be written to logcat.
/// Level 0 is fatal errors only, 1 adds errors.
pub fn set_log_verbosity_level(level: i32) -> Result<(), Error> {
    let response = execute(&json!({
        "@type": "setLogVerbosityLevel",
        "new_verbosity_level": level,
    }))?;
    match response["@type"].as_str() {
        Some("ok") => Ok(()),
        _ => Err(Error::Unexpected { expected: "ok" }),
    }
}

/// TDLib version, for example `1.8.70`.
pub fn version() -> Result<String, Error> {
    string_option("version")
}

/// Git commit TDLib was built from.
pub fn commit_hash() -> Result<String, Error> {
    string_option("commit_hash")
}

/// `getOption` is synchronous only for `version` and `commit_hash`.
fn string_option(name: &str) -> Result<String, Error> {
    let response = execute(&json!({ "@type": "getOption", "name": name }))?;
    match (response["@type"].as_str(), response["value"].as_str()) {
        (Some("optionValueString"), Some(value)) => Ok(value.to_owned()),
        _ => Err(Error::Unexpected {
            expected: "optionValueString",
        }),
    }
}

fn execute(request: &Value) -> Result<Value, Error> {
    let raw = tdlib_sys::execute(&request.to_string())?.ok_or(Error::NoResponse)?;
    let response: Value = serde_json::from_str(&raw)?;
    if response["@type"].as_str() == Some("error") {
        return Err(Error::Td {
            code: response["code"].as_i64().unwrap_or_default(),
            message: response["message"].as_str().unwrap_or_default().to_owned(),
        });
    }
    Ok(response)
}
