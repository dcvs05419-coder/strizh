//! Login state machine.
//!
//! Pure logic: no I/O, no clock, no TDLib. The caller feeds it TDLib states
//! and user commands and executes the returned [`Effect`]s. Nothing here
//! implements `Debug` in a way that prints phone numbers, codes, passwords or
//! the API hash.

use std::fmt;

const REGISTRATION_TEXT: &str = "Для этого номера нет аккаунта Telegram. \
Зарегистрируйтесь в официальном приложении и войдите снова.";

/// Telegram API keys from my.telegram.org.
#[derive(Clone, PartialEq, Eq)]
pub struct ApiCredentials {
    api_id: i32,
    api_hash: String,
    use_test_dc: bool,
}

impl ApiCredentials {
    /// Validates user input. `api_hash` is 32 hexadecimal characters.
    pub fn parse(api_id: &str, api_hash: &str, use_test_dc: bool) -> Result<Self, InputError> {
        let api_id = api_id
            .trim()
            .parse::<i32>()
            .ok()
            .filter(|id| *id > 0)
            .ok_or(InputError::ApiId)?;
        let api_hash = api_hash.trim();
        if api_hash.len() != 32 || !api_hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(InputError::ApiHash);
        }
        Ok(Self {
            api_id,
            api_hash: api_hash.to_ascii_lowercase(),
            use_test_dc,
        })
    }

    pub fn api_id(&self) -> i32 {
        self.api_id
    }

    pub fn api_hash(&self) -> &str {
        &self.api_hash
    }

    /// Whether to use Telegram's test servers instead of the real ones.
    pub fn use_test_dc(&self) -> bool {
        self.use_test_dc
    }
}

impl fmt::Debug for ApiCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ApiCredentials(<hidden>)")
    }
}

/// Rejected user input, with text that can be shown as is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputError {
    ApiId,
    ApiHash,
    Phone,
    Code,
    Password,
}

impl fmt::Display for InputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::ApiId => "api_id должен быть положительным числом",
            Self::ApiHash => "api_hash состоит из 32 символов: цифры и буквы a-f",
            Self::Phone => "Введите номер в международном формате, например +79991234567",
            Self::Code => "Введите код из сообщения: только цифры",
            Self::Password => "Введите пароль",
        })
    }
}

impl std::error::Error for InputError {}

/// Turns `+7 (999) 123-45-67` into `+79991234567`.
pub fn normalize_phone(raw: &str) -> Result<String, InputError> {
    let trimmed = raw.trim();
    let body = trimmed.strip_prefix('+').unwrap_or(trimmed);
    let mut digits = String::new();
    for c in body.chars() {
        match c {
            '0'..='9' => digits.push(c),
            ' ' | '-' | '(' | ')' => {}
            _ => return Err(InputError::Phone),
        }
    }
    if (5..=15).contains(&digits.len()) {
        Ok(format!("+{digits}"))
    } else {
        Err(InputError::Phone)
    }
}

fn normalize_code(raw: &str) -> Result<String, InputError> {
    let code = raw.trim();
    if (1..=10).contains(&code.len()) && code.bytes().all(|b| b.is_ascii_digit()) {
        Ok(code.to_owned())
    } else {
        Err(InputError::Code)
    }
}

/// Authorization state reported by TDLib.
#[derive(Clone, PartialEq, Eq)]
pub enum TdState {
    WaitParameters,
    WaitPhone,
    WaitCode {
        phone: String,
    },
    WaitPassword {
        hint: String,
    },
    WaitRegistration,
    Ready,
    LoggingOut,
    Closing,
    Closed,
    /// A step this client does not implement, with text for the user.
    Unsupported(String),
}

impl TdState {
    pub fn name(&self) -> &'static str {
        match self {
            Self::WaitParameters => "WaitParameters",
            Self::WaitPhone => "WaitPhone",
            Self::WaitCode { .. } => "WaitCode",
            Self::WaitPassword { .. } => "WaitPassword",
            Self::WaitRegistration => "WaitRegistration",
            Self::Ready => "Ready",
            Self::LoggingOut => "LoggingOut",
            Self::Closing => "Closing",
            Self::Closed => "Closed",
            Self::Unsupported(_) => "Unsupported",
        }
    }
}

impl fmt::Debug for TdState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// What the user asked for on the login screens.
#[derive(Clone, PartialEq, Eq)]
pub enum Command {
    SubmitCredentials {
        api_id: String,
        api_hash: String,
        use_test_dc: bool,
    },
    SubmitPhone(String),
    SubmitCode(String),
    SubmitPassword(String),
    LogOut,
    /// Forget the saved API keys and start over.
    ResetCredentials,
    /// The wait after `FLOOD_WAIT` is over.
    CooldownElapsed,
    /// Chat list: show the tab with this index.
    SelectTab(usize),
    /// Chat list: try loading the selected list again.
    RetryChats,
    /// Chat list: open the chat shown in this row.
    OpenRow(usize),
    /// Leave the open chat.
    CloseChat,
    /// Load earlier messages of the open chat.
    LoadOlder,
    /// Send a text message to the open chat.
    SendMessage(String),
    /// Search chats, contacts and channels; an empty query ends the search.
    Search(String),
    /// Proxy screen: read the list again.
    RefreshProxies,
    /// Add a proxy from the form. An empty secret means SOCKS5.
    AddProxy {
        server: String,
        port: String,
        secret: String,
        login: String,
        password: String,
    },
    /// Add a proxy from a `tg://proxy`, `tg://socks` or `t.me` link.
    AddProxyLink(String),
    EnableProxy(i32),
    DisableProxy,
    RemoveProxy(i32),
}

impl Command {
    /// True for commands that the login state machine does not handle.
    pub fn is_app_level(&self) -> bool {
        matches!(
            self,
            Self::SelectTab(_)
                | Self::RetryChats
                | Self::OpenRow(_)
                | Self::CloseChat
                | Self::LoadOlder
                | Self::SendMessage(_)
                | Self::Search(_)
                | Self::RefreshProxies
                | Self::AddProxy { .. }
                | Self::AddProxyLink(_)
                | Self::EnableProxy(_)
                | Self::DisableProxy
                | Self::RemoveProxy(_)
        )
    }
}

impl fmt::Debug for Command {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::SubmitCredentials { .. } => "SubmitCredentials",
            Self::SubmitPhone(_) => "SubmitPhone",
            Self::SubmitCode(_) => "SubmitCode",
            Self::SubmitPassword(_) => "SubmitPassword",
            Self::LogOut => "LogOut",
            Self::ResetCredentials => "ResetCredentials",
            Self::CooldownElapsed => "CooldownElapsed",
            Self::SelectTab(_) => "SelectTab",
            Self::RetryChats => "RetryChats",
            Self::OpenRow(_) => "OpenRow",
            Self::CloseChat => "CloseChat",
            Self::LoadOlder => "LoadOlder",
            Self::SendMessage(_) => "SendMessage",
            Self::Search(_) => "Search",
            Self::RefreshProxies => "RefreshProxies",
            Self::AddProxy { .. } => "AddProxy",
            Self::AddProxyLink(_) => "AddProxyLink",
            Self::EnableProxy(_) => "EnableProxy",
            Self::DisableProxy => "DisableProxy",
            Self::RemoveProxy(_) => "RemoveProxy",
        })
    }
}

/// A TDLib request that the caller must perform.
#[derive(Clone, PartialEq, Eq)]
pub enum Request {
    SetParameters(ApiCredentials),
    SetPhone(String),
    CheckCode(String),
    CheckPassword(String),
    LogOut,
    Close,
}

impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::SetParameters(_) => "SetParameters",
            Self::SetPhone(_) => "SetPhone",
            Self::CheckCode(_) => "CheckCode",
            Self::CheckPassword(_) => "CheckPassword",
            Self::LogOut => "LogOut",
            Self::Close => "Close",
        })
    }
}

/// Work for the caller after the state machine has reacted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    Send(Request),
    SaveCredentials(ApiCredentials),
    ForgetCredentials,
    /// Do nothing for this many seconds, then send [`Command::CooldownElapsed`].
    Wait(u32),
}

/// Which screen to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Starting,
    NeedCredentials,
    Phone,
    Code { phone: String },
    Password { hint: String },
    Message(String),
    LoggedIn,
    LoggingOut,
}

/// Everything the UI needs to draw the login flow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Screen {
    pub step: Step,
    pub error: Option<String>,
    pub busy: bool,
}

/// The login flow.
#[derive(Debug)]
pub struct Auth {
    credentials: Option<ApiCredentials>,
    state: Option<TdState>,
    error: Option<String>,
    busy: bool,
    cooldown: bool,
}

impl Auth {
    pub fn new(credentials: Option<ApiCredentials>) -> Self {
        Self {
            credentials,
            state: None,
            error: None,
            busy: false,
            cooldown: false,
        }
    }

    /// TDLib reported an authorization state. Repeats are ignored.
    pub fn on_state(&mut self, state: TdState) -> Vec<Effect> {
        if self.state.as_ref() == Some(&state) {
            return Vec::new();
        }
        self.busy = false;
        self.error = None;
        self.state = Some(state);
        if self.state == Some(TdState::WaitParameters)
            && let Some(credentials) = self.credentials.clone()
        {
            self.busy = true;
            return vec![Effect::Send(Request::SetParameters(credentials))];
        }
        Vec::new()
    }

    /// The user did something.
    pub fn on_command(&mut self, command: Command) -> Vec<Effect> {
        match command {
            // Handled by the chat list, not by the login flow.
            Command::SelectTab(_)
            | Command::RetryChats
            | Command::OpenRow(_)
            | Command::CloseChat
            | Command::LoadOlder
            | Command::SendMessage(_)
            | Command::Search(_)
            | Command::RefreshProxies
            | Command::AddProxy { .. }
            | Command::AddProxyLink(_)
            | Command::EnableProxy(_)
            | Command::DisableProxy
            | Command::RemoveProxy(_) => Vec::new(),
            Command::CooldownElapsed => {
                self.cooldown = false;
                self.error = None;
                Vec::new()
            }
            Command::SubmitCredentials {
                api_id,
                api_hash,
                use_test_dc,
            } => self.submit_credentials(&api_id, &api_hash, use_test_dc),
            Command::ResetCredentials => {
                if self.busy || self.state != Some(TdState::WaitPhone) {
                    return Vec::new();
                }
                self.credentials = None;
                self.busy = true;
                self.error = None;
                vec![Effect::ForgetCredentials, Effect::Send(Request::Close)]
            }
            Command::LogOut => {
                if self.can_submit() && self.state == Some(TdState::Ready) {
                    self.busy = true;
                    self.error = None;
                    vec![Effect::Send(Request::LogOut)]
                } else {
                    Vec::new()
                }
            }
            Command::SubmitPhone(raw) => {
                if !matches!(self.state, Some(TdState::WaitPhone)) {
                    return Vec::new();
                }
                self.submit(normalize_phone(&raw), Request::SetPhone)
            }
            Command::SubmitCode(raw) => {
                if !matches!(self.state, Some(TdState::WaitCode { .. })) {
                    return Vec::new();
                }
                self.submit(normalize_code(&raw), Request::CheckCode)
            }
            Command::SubmitPassword(raw) => {
                if !matches!(self.state, Some(TdState::WaitPassword { .. })) {
                    return Vec::new();
                }
                let password = if raw.is_empty() {
                    Err(InputError::Password)
                } else {
                    Ok(raw)
                };
                self.submit(password, Request::CheckPassword)
            }
        }
    }

    /// A request returned an error.
    pub fn on_failure(&mut self, code: i64, message: &str) -> Vec<Effect> {
        self.busy = false;
        self.error = Some(describe_error(code, message));
        match retry_after(message) {
            Some(seconds) => {
                self.cooldown = true;
                vec![Effect::Wait(seconds)]
            }
            None => Vec::new(),
        }
    }

    pub fn screen(&self) -> Screen {
        let step = match &self.state {
            None => Step::Starting,
            Some(TdState::WaitParameters) if self.credentials.is_none() => Step::NeedCredentials,
            Some(TdState::WaitParameters) => Step::Starting,
            Some(TdState::WaitPhone) => Step::Phone,
            Some(TdState::WaitCode { phone }) => Step::Code {
                phone: phone.clone(),
            },
            Some(TdState::WaitPassword { hint }) => Step::Password { hint: hint.clone() },
            Some(TdState::WaitRegistration) => Step::Message(REGISTRATION_TEXT.to_owned()),
            Some(TdState::Unsupported(text)) => Step::Message(text.clone()),
            Some(TdState::Ready) => Step::LoggedIn,
            Some(TdState::LoggingOut | TdState::Closing | TdState::Closed) => Step::LoggingOut,
        };
        Screen {
            step,
            error: self.error.clone(),
            busy: self.busy || self.cooldown,
        }
    }

    fn can_submit(&self) -> bool {
        !self.busy && !self.cooldown
    }

    fn submit<T>(
        &mut self,
        input: Result<T, InputError>,
        make: impl FnOnce(T) -> Request,
    ) -> Vec<Effect> {
        if !self.can_submit() {
            return Vec::new();
        }
        match input {
            Ok(value) => {
                self.busy = true;
                self.error = None;
                vec![Effect::Send(make(value))]
            }
            Err(error) => {
                self.error = Some(error.to_string());
                Vec::new()
            }
        }
    }

    fn submit_credentials(&mut self, api_id: &str, api_hash: &str, test: bool) -> Vec<Effect> {
        if self.credentials.is_some() || self.busy {
            return Vec::new();
        }
        match ApiCredentials::parse(api_id, api_hash, test) {
            Ok(credentials) => {
                self.credentials = Some(credentials.clone());
                self.error = None;
                let mut effects = vec![Effect::SaveCredentials(credentials.clone())];
                if self.state == Some(TdState::WaitParameters) {
                    self.busy = true;
                    effects.push(Effect::Send(Request::SetParameters(credentials)));
                }
                effects
            }
            Err(error) => {
                self.error = Some(error.to_string());
                Vec::new()
            }
        }
    }
}

/// Seconds to wait, from `FLOOD_WAIT_30` or `Too Many Requests: retry after 30`.
fn retry_after(message: &str) -> Option<u32> {
    let tail = message
        .strip_prefix("FLOOD_WAIT_")
        .or_else(|| message.split("retry after ").nth(1))?;
    let digits: String = tail.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse::<u32>().ok().map(|seconds| seconds.max(1))
}

fn describe_error(code: i64, message: &str) -> String {
    if let Some(seconds) = retry_after(message) {
        return format!("Слишком много попыток. Подождите {seconds} с.");
    }
    match message {
        "PHONE_NUMBER_INVALID" => "Неверный номер телефона".to_owned(),
        "PHONE_NUMBER_BANNED" => "Этот номер заблокирован в Telegram".to_owned(),
        "PHONE_NUMBER_FLOOD" => "Слишком много запросов кода для этого номера".to_owned(),
        "PHONE_CODE_INVALID" => "Неверный код".to_owned(),
        "PHONE_CODE_EMPTY" => "Введите код".to_owned(),
        "PHONE_CODE_EXPIRED" => {
            "Код устарел. Перезапустите приложение и запросите новый".to_owned()
        }
        "PASSWORD_HASH_INVALID" => "Неверный пароль".to_owned(),
        "API_ID_INVALID" | "API_ID_PUBLISHED_FLOOD" => {
            "Telegram не принял api_id или api_hash".to_owned()
        }
        "LOCAL_STORAGE" => "Не удалось прочитать или записать данные приложения".to_owned(),
        "CLIENT_CLOSED" => "Соединение с TDLib закрыто".to_owned(),
        _ => format!("Ошибка Telegram {code}: {message}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HASH: &str = "0123456789abcdef0123456789ABCDEF";

    fn creds() -> ApiCredentials {
        ApiCredentials::parse("12345", HASH, false).expect("valid test credentials")
    }

    fn sent(effects: &[Effect]) -> Vec<Request> {
        effects
            .iter()
            .filter_map(|e| match e {
                Effect::Send(r) => Some(r.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn credentials_are_validated_and_hidden() {
        assert_eq!(
            ApiCredentials::parse("0", HASH, false),
            Err(InputError::ApiId)
        );
        assert_eq!(
            ApiCredentials::parse("abc", HASH, false),
            Err(InputError::ApiId)
        );
        assert_eq!(
            ApiCredentials::parse("1", "short", false),
            Err(InputError::ApiHash)
        );
        assert_eq!(
            ApiCredentials::parse("1", &"g".repeat(32), false),
            Err(InputError::ApiHash)
        );
        let c = creds();
        assert_eq!(c.api_hash(), HASH.to_ascii_lowercase());
        assert!(!format!("{c:?}").contains("0123"));
    }

    #[test]
    fn phone_is_normalized() {
        assert_eq!(
            normalize_phone("+7 (999) 123-45-67").as_deref(),
            Ok("+79991234567")
        );
        assert_eq!(
            normalize_phone("79991234567").as_deref(),
            Ok("+79991234567")
        );
        assert_eq!(normalize_phone("12"), Err(InputError::Phone));
        assert_eq!(normalize_phone("+7abc"), Err(InputError::Phone));
        assert_eq!(normalize_phone("+1234567890123456"), Err(InputError::Phone));
    }

    #[test]
    fn parameters_are_sent_once_when_credentials_exist() {
        let mut auth = Auth::new(Some(creds()));
        let first = auth.on_state(TdState::WaitParameters);
        assert_eq!(sent(&first), vec![Request::SetParameters(creds())]);
        assert!(auth.on_state(TdState::WaitParameters).is_empty());
        assert_eq!(auth.screen().step, Step::Starting);
        assert!(auth.screen().busy);
    }

    #[test]
    fn missing_credentials_ask_the_user_then_continue() {
        let mut auth = Auth::new(None);
        assert!(auth.on_state(TdState::WaitParameters).is_empty());
        assert_eq!(auth.screen().step, Step::NeedCredentials);

        let bad = auth.on_command(Command::SubmitCredentials {
            api_id: "x".into(),
            api_hash: HASH.into(),
            use_test_dc: false,
        });
        assert!(bad.is_empty());
        assert!(auth.screen().error.is_some());

        let ok = auth.on_command(Command::SubmitCredentials {
            api_id: "12345".into(),
            api_hash: HASH.into(),
            use_test_dc: false,
        });
        assert_eq!(ok[0], Effect::SaveCredentials(creds()));
        assert_eq!(sent(&ok), vec![Request::SetParameters(creds())]);
    }

    #[test]
    fn credentials_before_tdlib_state_wait_for_it() {
        let mut auth = Auth::new(None);
        let effects = auth.on_command(Command::SubmitCredentials {
            api_id: "12345".into(),
            api_hash: HASH.into(),
            use_test_dc: false,
        });
        assert!(sent(&effects).is_empty());
        let after = auth.on_state(TdState::WaitParameters);
        assert_eq!(sent(&after), vec![Request::SetParameters(creds())]);
    }

    #[test]
    fn full_login_with_password() {
        let mut auth = Auth::new(Some(creds()));
        auth.on_state(TdState::WaitPhone);
        let fx = auth.on_command(Command::SubmitPhone("+7 999 123 45 67".into()));
        assert_eq!(sent(&fx), vec![Request::SetPhone("+79991234567".into())]);
        assert!(auth.screen().busy);

        auth.on_state(TdState::WaitCode {
            phone: "+79991234567".into(),
        });
        assert!(!auth.screen().busy);
        let fx = auth.on_command(Command::SubmitCode(" 12345 ".into()));
        assert_eq!(sent(&fx), vec![Request::CheckCode("12345".into())]);

        auth.on_state(TdState::WaitPassword { hint: "pet".into() });
        let fx = auth.on_command(Command::SubmitPassword(" pass ".into()));
        assert_eq!(sent(&fx), vec![Request::CheckPassword(" pass ".into())]);

        auth.on_state(TdState::Ready);
        assert_eq!(auth.screen().step, Step::LoggedIn);
    }

    #[test]
    fn bad_input_is_not_sent() {
        let mut auth = Auth::new(Some(creds()));
        auth.on_state(TdState::WaitPhone);
        assert!(
            auth.on_command(Command::SubmitPhone("abc".into()))
                .is_empty()
        );
        assert_eq!(
            auth.screen().error.as_deref(),
            Some(InputError::Phone.to_string().as_str())
        );
        assert!(!auth.screen().busy);

        auth.on_state(TdState::WaitCode {
            phone: String::new(),
        });
        assert!(
            auth.on_command(Command::SubmitCode("12a".into()))
                .is_empty()
        );
        auth.on_state(TdState::WaitPassword {
            hint: String::new(),
        });
        assert!(
            auth.on_command(Command::SubmitPassword(String::new()))
                .is_empty()
        );
    }

    #[test]
    fn commands_for_another_step_are_ignored() {
        let mut auth = Auth::new(Some(creds()));
        auth.on_state(TdState::WaitPhone);
        assert!(
            auth.on_command(Command::SubmitCode("12345".into()))
                .is_empty()
        );
        assert!(auth.on_command(Command::LogOut).is_empty());
    }

    #[test]
    fn no_double_submit_while_busy() {
        let mut auth = Auth::new(Some(creds()));
        auth.on_state(TdState::WaitPhone);
        assert_eq!(
            auth.on_command(Command::SubmitPhone("+79991234567".into()))
                .len(),
            1
        );
        assert!(
            auth.on_command(Command::SubmitPhone("+79991234567".into()))
                .is_empty()
        );
    }

    #[test]
    fn wrong_code_shows_error_and_allows_retry() {
        let mut auth = Auth::new(Some(creds()));
        auth.on_state(TdState::WaitCode { phone: "+7".into() });
        auth.on_command(Command::SubmitCode("11111".into()));
        assert!(auth.on_failure(400, "PHONE_CODE_INVALID").is_empty());
        let screen = auth.screen();
        assert_eq!(screen.error.as_deref(), Some("Неверный код"));
        assert!(!screen.busy);
        assert_eq!(
            auth.on_command(Command::SubmitCode("22222".into())).len(),
            1
        );
    }

    #[test]
    fn flood_wait_blocks_until_cooldown_elapses() {
        let mut auth = Auth::new(Some(creds()));
        auth.on_state(TdState::WaitPhone);
        auth.on_command(Command::SubmitPhone("+79991234567".into()));
        let fx = auth.on_failure(420, "FLOOD_WAIT_30");
        assert_eq!(fx, vec![Effect::Wait(30)]);
        assert!(auth.screen().busy);
        assert!(
            auth.on_command(Command::SubmitPhone("+79991234567".into()))
                .is_empty()
        );
        auth.on_command(Command::CooldownElapsed);
        assert!(!auth.screen().busy);
        assert_eq!(
            auth.on_command(Command::SubmitPhone("+79991234567".into()))
                .len(),
            1
        );
    }

    #[test]
    fn retry_after_formats() {
        assert_eq!(retry_after("FLOOD_WAIT_17"), Some(17));
        assert_eq!(retry_after("Too Many Requests: retry after 5"), Some(5));
        assert_eq!(retry_after("PHONE_CODE_INVALID"), None);
        assert_eq!(retry_after("FLOOD_WAIT_x"), None);
    }

    #[test]
    fn log_out_and_reset() {
        let mut auth = Auth::new(Some(creds()));
        auth.on_state(TdState::Ready);
        assert_eq!(
            sent(&auth.on_command(Command::LogOut)),
            vec![Request::LogOut]
        );

        let mut auth = Auth::new(Some(creds()));
        auth.on_state(TdState::WaitPhone);
        let fx = auth.on_command(Command::ResetCredentials);
        assert_eq!(
            fx,
            vec![Effect::ForgetCredentials, Effect::Send(Request::Close)]
        );
    }

    #[test]
    fn unsupported_and_closing_states() {
        let mut auth = Auth::new(Some(creds()));
        auth.on_state(TdState::WaitRegistration);
        assert!(matches!(auth.screen().step, Step::Message(_)));
        auth.on_state(TdState::Closing);
        assert_eq!(auth.screen().step, Step::LoggingOut);
    }
}
