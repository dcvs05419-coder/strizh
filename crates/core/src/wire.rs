//! Reading TDLib JSON into [`TdState`]. Unknown shapes never panic.

use serde_json::Value;

use crate::auth::TdState;

impl TdState {
    /// Accepts `updateAuthorizationState` or a bare `authorizationState*`
    /// object (the answer to `getAuthorizationState`).
    pub fn from_json(value: &Value) -> Option<Self> {
        let state = if value["@type"].as_str() == Some("updateAuthorizationState") {
            &value["authorization_state"]
        } else {
            value
        };
        let kind = state["@type"].as_str()?;
        if !kind.starts_with("authorizationState") {
            return None;
        }
        Some(match kind {
            "authorizationStateWaitTdlibParameters" => Self::WaitParameters,
            "authorizationStateWaitPhoneNumber" => Self::WaitPhone,
            "authorizationStateWaitCode" => Self::WaitCode {
                phone: text(&state["code_info"]["phone_number"]),
            },
            "authorizationStateWaitPassword" => Self::WaitPassword {
                hint: text(&state["password_hint"]),
            },
            "authorizationStateWaitRegistration" => Self::WaitRegistration,
            "authorizationStateReady" => Self::Ready,
            "authorizationStateLoggingOut" => Self::LoggingOut,
            "authorizationStateClosing" => Self::Closing,
            "authorizationStateClosed" => Self::Closed,
            _ => Self::Unsupported(
                "Этот способ входа пока не поддерживается. \
                 Войдите по номеру и коду из Telegram."
                    .to_owned(),
            ),
        })
    }
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn parses_updates_and_bare_states() {
        let update = json!({
            "@type": "updateAuthorizationState",
            "authorization_state": {"@type": "authorizationStateWaitPhoneNumber"}
        });
        assert_eq!(TdState::from_json(&update), Some(TdState::WaitPhone));
        let bare = json!({"@type": "authorizationStateReady"});
        assert_eq!(TdState::from_json(&bare), Some(TdState::Ready));
    }

    #[test]
    fn reads_code_and_password_details() {
        let code = json!({
            "@type": "authorizationStateWaitCode",
            "code_info": {"phone_number": "79991234567", "future": 1}
        });
        assert_eq!(
            TdState::from_json(&code),
            Some(TdState::WaitCode {
                phone: "79991234567".into()
            })
        );
        let password = json!({"@type": "authorizationStateWaitPassword", "password_hint": "pet"});
        assert_eq!(
            TdState::from_json(&password),
            Some(TdState::WaitPassword { hint: "pet".into() })
        );
        let empty = json!({"@type": "authorizationStateWaitCode"});
        assert_eq!(
            TdState::from_json(&empty),
            Some(TdState::WaitCode {
                phone: String::new()
            })
        );
    }

    #[test]
    fn unknown_things_do_not_fail() {
        assert_eq!(
            TdState::from_json(&json!({"@type": "updateNewMessage"})),
            None
        );
        assert_eq!(TdState::from_json(&json!(42)), None);
        assert!(matches!(
            TdState::from_json(&json!({"@type": "authorizationStateWaitEmailAddress"})),
            Some(TdState::Unsupported(_))
        ));
        assert!(matches!(
            TdState::from_json(&json!({"@type": "authorizationStateSomethingNew"})),
            Some(TdState::Unsupported(_))
        ));
    }
}
