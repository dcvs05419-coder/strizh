//! Messages of the open conversation. Pure state: TDLib answers and updates
//! go in, a ready-to-draw view comes out.

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::chats::{ChatKind, ChatStore, content_text, message_time_text};

/// Telegram accepts at most this many characters in one text message.
const MAX_TEXT_CHARS: usize = 4096;

/// Checks the text typed by the user. `Ok(None)` means "nothing to send".
pub fn prepare_text(input: &str) -> Result<Option<String>, String> {
    let text = input.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let length = text.chars().count();
    if length > MAX_TEXT_CHARS {
        return Err(format!(
            "Сообщение слишком длинное: {length} из {MAX_TEXT_CHARS} символов."
        ));
    }
    Ok(Some(text.to_owned()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sender {
    User(i64),
    Chat(i64),
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Delivery {
    Sent,
    Pending,
    Failed,
}

#[derive(Debug, Clone)]
struct Msg {
    id: i64,
    date: i64,
    outgoing: bool,
    sender: Sender,
    text: String,
    delivery: Delivery,
}

impl Msg {
    fn from_json(message: &Value) -> Option<Self> {
        let id = message["id"].as_i64()?;
        let sender = match message["sender_id"]["@type"].as_str() {
            Some("messageSenderUser") => message["sender_id"]["user_id"]
                .as_i64()
                .map_or(Sender::Unknown, Sender::User),
            Some("messageSenderChat") => message["sender_id"]["chat_id"]
                .as_i64()
                .map_or(Sender::Unknown, Sender::Chat),
            _ => Sender::Unknown,
        };
        let delivery = match message["sending_state"]["@type"].as_str() {
            Some("messageSendingStatePending") => Delivery::Pending,
            Some("messageSendingStateFailed") => Delivery::Failed,
            _ => Delivery::Sent,
        };
        Some(Self {
            id,
            date: message["date"].as_i64().unwrap_or(0),
            outgoing: message["is_outgoing"].as_bool().unwrap_or(false),
            sender,
            text: content_text(&message["content"], true),
            delivery,
        })
    }
}

/// One bubble.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageRow {
    pub id: i64,
    /// Sender name; empty when it is not worth showing.
    pub sender: String,
    pub text: String,
    pub time: String,
    pub outgoing: bool,
    /// "" for incoming, otherwise a short mark of the delivery state.
    pub status: String,
    pub failed: bool,
    /// Length of the longest line, to size the bubble (capped).
    pub longest_line: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessagesView {
    pub chat_id: i64,
    pub title: String,
    pub rows: Vec<MessageRow>,
    pub can_load_older: bool,
    pub loading: bool,
    pub error: String,
    pub can_send: bool,
}

#[derive(Debug, Default)]
pub struct MessageStore {
    chat_id: Option<i64>,
    msgs: HashMap<i64, Msg>,
    /// The newest page has arrived (paging "older" is meaningful only then).
    initial: bool,
    end_reached: bool,
    loading: bool,
    error: Option<String>,
    viewed: HashSet<i64>,
}

impl MessageStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn chat_id(&self) -> Option<i64> {
        self.chat_id
    }

    /// Starts showing `chat_id` and forgets the previous conversation.
    pub fn open(&mut self, chat_id: i64) {
        *self = Self {
            chat_id: Some(chat_id),
            ..Self::default()
        };
    }

    pub fn close(&mut self) {
        *self = Self::default();
    }

    pub fn set_error(&mut self, message: impl Into<String>) {
        self.error = Some(message.into());
    }

    pub fn clear_error(&mut self) {
        self.error = None;
    }

    /// Reserves the next history request. Returns the message id to start
    /// from (0 = the newest), or `None` if nothing should be requested now.
    pub fn begin_load(&mut self) -> Option<i64> {
        if self.chat_id.is_none() || self.loading || self.end_reached {
            return None;
        }
        self.loading = true;
        self.error = None;
        if !self.initial {
            return Some(0);
        }
        // Local ids of unsent messages are not positions in the history.
        let oldest = self
            .msgs
            .values()
            .filter(|m| m.delivery == Delivery::Sent)
            .min_by_key(|m| (m.date, m.id))
            .map_or(0, |m| m.id);
        Some(oldest)
    }

    /// Stores a page of history for `chat_id`. `end` is true when there is
    /// nothing older. A page for another chat is ignored.
    pub fn finish_load(&mut self, chat_id: i64, result: Result<(Vec<Value>, bool), String>) {
        if self.chat_id != Some(chat_id) {
            return;
        }
        self.loading = false;
        match result {
            Ok((messages, end)) => {
                for message in &messages {
                    if let Some(msg) = Msg::from_json(message) {
                        self.msgs.entry(msg.id).or_insert(msg);
                    }
                }
                self.initial = true;
                self.end_reached = end;
            }
            Err(message) => self.error = Some(message),
        }
    }

    /// Reacts to a TDLib update. Returns true if the view changed.
    pub fn apply(&mut self, update: &Value) -> bool {
        let Some(open) = self.chat_id else {
            return false;
        };
        match update["@type"].as_str().unwrap_or_default() {
            "updateNewMessage" => {
                let message = &update["message"];
                if message["chat_id"].as_i64() != Some(open) {
                    return false;
                }
                match Msg::from_json(message) {
                    Some(msg) => {
                        self.msgs.insert(msg.id, msg);
                        true
                    }
                    None => false,
                }
            }
            "updateMessageSendSucceeded" => {
                let message = &update["message"];
                if message["chat_id"].as_i64() != Some(open) {
                    return false;
                }
                if let Some(old) = update["old_message_id"].as_i64() {
                    self.msgs.remove(&old);
                }
                if let Some(msg) = Msg::from_json(message) {
                    self.msgs.insert(msg.id, msg);
                }
                true
            }
            "updateMessageSendFailed" => {
                let message = &update["message"];
                if message["chat_id"].as_i64() != Some(open) {
                    return false;
                }
                if let Some(old) = update["old_message_id"].as_i64() {
                    self.msgs.remove(&old);
                }
                if let Some(mut msg) = Msg::from_json(message) {
                    msg.delivery = Delivery::Failed;
                    self.msgs.insert(msg.id, msg);
                }
                true
            }
            "updateMessageContent" => {
                if update["chat_id"].as_i64() != Some(open) {
                    return false;
                }
                let Some(id) = update["message_id"].as_i64() else {
                    return false;
                };
                match self.msgs.get_mut(&id) {
                    Some(msg) => {
                        msg.text = content_text(&update["new_content"], true);
                        true
                    }
                    None => false,
                }
            }
            "updateDeleteMessages" => {
                // `from_cache` alone only means "evicted from memory".
                if update["chat_id"].as_i64() != Some(open)
                    || !update["is_permanent"].as_bool().unwrap_or(false)
                {
                    return false;
                }
                let mut changed = false;
                for id in update["message_ids"].as_array().into_iter().flatten() {
                    if let Some(id) = id.as_i64() {
                        changed |= self.msgs.remove(&id).is_some();
                    }
                }
                changed
            }
            _ => false,
        }
    }

    /// Incoming messages that were not reported as viewed yet.
    pub fn take_unviewed(&mut self) -> Option<(i64, Vec<i64>)> {
        let chat_id = self.chat_id?;
        let ids: Vec<i64> = self
            .msgs
            .values()
            .filter(|m| !m.outgoing && m.delivery == Delivery::Sent && !self.viewed.contains(&m.id))
            .map(|m| m.id)
            .collect();
        if ids.is_empty() {
            return None;
        }
        self.viewed.extend(ids.iter().copied());
        Some((chat_id, ids))
    }

    pub fn view(&self, chats: &ChatStore, now: i64, utc_offset: i32) -> Option<MessagesView> {
        let chat_id = self.chat_id?;
        let kind = chats.kind_of(chat_id);
        let in_group = kind == Some(ChatKind::Group);
        let read_outbox = chats.read_outbox_of(chat_id);
        let mut sorted: Vec<&Msg> = self.msgs.values().collect();
        sorted.sort_by_key(|m| (m.date, m.id));
        let rows = sorted
            .into_iter()
            .map(|m| {
                let sender = if m.outgoing || !in_group {
                    String::new()
                } else {
                    match m.sender {
                        Sender::User(id) => {
                            chats.user_name(id).unwrap_or("Пользователь").to_owned()
                        }
                        Sender::Chat(id) => chats.title_of(id).unwrap_or("Чат").to_owned(),
                        Sender::Unknown => String::new(),
                    }
                };
                let status = match (m.outgoing, m.delivery) {
                    (false, _) => "",
                    (true, Delivery::Pending) => "…",
                    (true, Delivery::Failed) => "не отправлено",
                    (true, Delivery::Sent) if m.id <= read_outbox => "✓✓",
                    (true, Delivery::Sent) => "✓",
                };
                let text = if m.text.is_empty() {
                    "Сообщение".to_owned()
                } else {
                    m.text.clone()
                };
                let longest = text.lines().map(|l| l.chars().count()).max().unwrap_or(0);
                MessageRow {
                    id: m.id,
                    sender,
                    text,
                    time: message_time_text(m.date, now, utc_offset),
                    outgoing: m.outgoing,
                    status: status.to_owned(),
                    failed: m.delivery == Delivery::Failed,
                    longest_line: u32::try_from(longest.min(80)).unwrap_or(80),
                }
            })
            .collect();
        Some(MessagesView {
            chat_id,
            title: chats.title_of(chat_id).unwrap_or("Чат").to_owned(),
            rows,
            can_load_older: self.initial && !self.end_reached,
            loading: self.loading,
            error: self.error.clone().unwrap_or_default(),
            // Posting to channels needs admin rights that are not read yet.
            can_send: kind != Some(ChatKind::Channel),
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn message(id: i64, date: i64, outgoing: bool, text: &str) -> Value {
        json!({
            "@type": "message", "id": id, "chat_id": 7, "date": date,
            "is_outgoing": outgoing,
            "sender_id": {"@type": "messageSenderUser", "user_id": 5},
            "content": {"@type": "messageText", "text": {"text": text}},
        })
    }

    fn chats() -> ChatStore {
        let mut chats = ChatStore::new();
        chats.apply(&json!({"@type": "updateNewChat", "chat": {
            "id": 7, "title": "Группа", "type": {"@type": "chatTypeBasicGroup"},
            "last_read_outbox_message_id": 200,
        }}));
        chats.apply(&json!({"@type": "updateUser", "user": {"id": 5, "first_name": "Аня", "last_name": ""}}));
        chats
    }

    fn store_with(messages: Vec<Value>, end: bool) -> MessageStore {
        let mut store = MessageStore::new();
        store.open(7);
        assert_eq!(store.begin_load(), Some(0));
        store.finish_load(7, Ok((messages, end)));
        store
    }

    #[test]
    fn text_checks() {
        assert_eq!(prepare_text("  \n "), Ok(None));
        assert_eq!(prepare_text(" привет "), Ok(Some("привет".to_owned())));
        assert!(prepare_text(&"я".repeat(4097)).is_err());
        assert!(prepare_text(&"я".repeat(4096)).is_ok());
    }

    #[test]
    fn shows_oldest_first_with_names_and_read_marks() {
        let store = store_with(
            vec![
                message(300, 30, true, "новое"),
                message(100, 10, false, "старое"),
                message(200, 20, true, "среднее"),
            ],
            false,
        );
        let view = store.view(&chats(), 1_000, 0).unwrap();
        let texts: Vec<_> = view.rows.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(texts, ["старое", "среднее", "новое"]);
        assert_eq!(view.rows[0].sender, "Аня", "names are shown in groups");
        assert_eq!(view.rows[1].status, "✓✓", "id 200 is read");
        assert_eq!(view.rows[2].status, "✓", "id 300 is not read yet");
        assert!(view.can_load_older && view.can_send);
        assert_eq!(view.title, "Группа");
    }

    #[test]
    fn paging_starts_from_the_oldest_server_message() {
        let mut store = store_with(
            vec![message(100, 10, false, "a"), message(200, 20, false, "b")],
            false,
        );
        // An unsent message must not become the paging anchor.
        store.apply(&json!({"@type": "updateNewMessage", "message": {
            "id": 1, "chat_id": 7, "date": 5, "is_outgoing": true,
            "sending_state": {"@type": "messageSendingStatePending"},
            "content": {"@type": "messageText", "text": {"text": "x"}},
        }}));
        assert_eq!(store.begin_load(), Some(100));
        assert_eq!(store.begin_load(), None, "one request at a time");
        store.finish_load(
            7,
            Ok((
                vec![message(100, 10, false, "a"), message(50, 5, false, "z")],
                true,
            )),
        );
        assert_eq!(store.begin_load(), None, "the end is reached");
        let view = store.view(&chats(), 1_000, 0).unwrap();
        assert_eq!(view.rows.len(), 4, "message 100 is not duplicated");
        assert!(!view.can_load_older);
    }

    #[test]
    fn new_messages_arrive_before_history_without_breaking_paging() {
        let mut store = MessageStore::new();
        store.open(7);
        store
            .apply(&json!({"@type": "updateNewMessage", "message": message(900, 90, false, "hi")}));
        assert_eq!(
            store.begin_load(),
            Some(0),
            "first page is always the newest"
        );
    }

    #[test]
    fn send_lifecycle_replaces_the_local_id() {
        let mut store = store_with(vec![message(100, 10, false, "a")], true);
        let pending = json!({
            "id": 5, "chat_id": 7, "date": 50, "is_outgoing": true,
            "sending_state": {"@type": "messageSendingStatePending"},
            "content": {"@type": "messageText", "text": {"text": "привет"}},
        });
        assert!(store.apply(&json!({"@type": "updateNewMessage", "message": pending})));
        assert_eq!(store.view(&chats(), 60, 0).unwrap().rows[1].status, "…");

        let sent = message(400, 51, true, "привет");
        assert!(store.apply(&json!({
            "@type": "updateMessageSendSucceeded", "message": sent, "old_message_id": 5,
        })));
        let view = store.view(&chats(), 60, 0).unwrap();
        assert_eq!(view.rows.len(), 2);
        assert_eq!(view.rows[1].id, 400);
        assert_eq!(view.rows[1].status, "✓");

        let failed = message(6, 60, true, "ещё");
        assert!(store.apply(&json!({
            "@type": "updateMessageSendFailed", "message": failed, "old_message_id": 6,
            "error": {"code": 400, "message": "x"},
        })));
        let view = store.view(&chats(), 60, 0).unwrap();
        assert!(view.rows[2].failed);
        assert_eq!(view.rows[2].status, "не отправлено");
    }

    #[test]
    fn edits_deletes_and_other_chats() {
        let mut store = store_with(
            vec![message(100, 10, false, "a"), message(200, 20, false, "b")],
            true,
        );
        assert!(store.apply(&json!({
            "@type": "updateMessageContent", "chat_id": 7, "message_id": 100,
            "new_content": {"@type": "messageText", "text": {"text": "исправлено"}},
        })));
        assert!(!store.apply(&json!({
            "@type": "updateDeleteMessages", "chat_id": 7, "message_ids": [200],
            "is_permanent": false, "from_cache": true,
        })));
        assert!(store.apply(&json!({
            "@type": "updateDeleteMessages", "chat_id": 7, "message_ids": [200],
            "is_permanent": true, "from_cache": false,
        })));
        assert!(!store.apply(&json!({
            "@type": "updateNewMessage",
            "message": {"id": 1, "chat_id": 8, "date": 1, "content": {}},
        })));
        let view = store.view(&chats(), 60, 0).unwrap();
        assert_eq!(view.rows.len(), 1);
        assert_eq!(view.rows[0].text, "исправлено");
    }

    #[test]
    fn stale_history_page_is_ignored() {
        let mut store = MessageStore::new();
        store.open(7);
        store.begin_load();
        store.open(8);
        store.finish_load(7, Ok((vec![message(1, 1, false, "x")], true)));
        assert!(store.view(&chats(), 1, 0).unwrap().rows.is_empty());
        assert_eq!(store.chat_id(), Some(8));
    }

    #[test]
    fn viewed_messages_are_reported_once() {
        let mut store = store_with(
            vec![message(100, 10, false, "a"), message(200, 20, true, "b")],
            true,
        );
        assert_eq!(store.take_unviewed(), Some((7, vec![100])));
        assert_eq!(store.take_unviewed(), None);
        store.close();
        assert_eq!(store.take_unviewed(), None);
        assert!(store.view(&chats(), 1, 0).is_none());
    }

    #[test]
    fn load_error_is_shown_and_retry_is_possible() {
        let mut store = MessageStore::new();
        store.open(7);
        store.begin_load();
        store.finish_load(7, Err("нет сети".to_owned()));
        assert_eq!(store.view(&chats(), 1, 0).unwrap().error, "нет сети");
        assert_eq!(store.begin_load(), Some(0));
        assert_eq!(store.view(&chats(), 1, 0).unwrap().error, "");
    }

    #[test]
    fn channels_are_read_only() {
        let mut chats = chats();
        chats.apply(&json!({"@type": "updateNewChat", "chat": {
            "id": 9, "title": "Канал", "type": {"@type": "chatTypeSupergroup", "is_channel": true},
        }}));
        let mut store = MessageStore::new();
        store.open(9);
        let view = store.view(&chats, 1, 0).unwrap();
        assert!(!view.can_send);
    }
}
