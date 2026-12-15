//! The chat list: built from TDLib updates, sorted by `chatPosition.order`.
//!
//! Pure state, no I/O. The caller feeds it every update and asks for a
//! [`ChatsView`] to draw; it also says which lists to load and which avatars
//! to download.

use std::collections::{HashMap, HashSet};

use serde_json::Value;

const PREVIEW_CHARS: usize = 80;

/// A chat list we can show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ListKey {
    Main,
    Folder(i32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatRow {
    pub id: i64,
    pub title: String,
    pub preview: String,
    pub time: String,
    pub unread: u32,
    pub pinned: bool,
    pub muted: bool,
    /// Local file of the small avatar, once downloaded.
    pub avatar_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabView {
    pub name: String,
    pub selected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListStatus {
    /// Nothing to show yet, chats are being loaded.
    Loading,
    Ready,
    /// Everything is loaded and the list is empty.
    Empty,
    /// Loading failed; rows that arrived before are still shown.
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatsView {
    pub tabs: Vec<TabView>,
    pub rows: Vec<ChatRow>,
    pub status: ListStatus,
    /// Text for the connection banner; `None` when connected.
    pub offline: Option<String>,
    /// The rows are search results, not the chat list.
    pub searching: bool,
}

#[derive(Debug, Clone)]
struct Photo {
    file_id: i32,
    path: Option<String>,
    requested: bool,
}

#[derive(Debug, Clone)]
struct Last {
    date: i64,
    preview: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatKind {
    Private,
    Group,
    Channel,
}

#[derive(Debug, Clone)]
struct Chat {
    kind: ChatKind,
    read_outbox: i64,
    title: String,
    photo: Option<Photo>,
    last: Option<Last>,
    /// List -> (order, is_pinned). Only lists we can show.
    positions: HashMap<ListKey, (i64, bool)>,
    unread: i64,
    marked_unread: bool,
    muted: bool,
}

#[derive(Debug)]
pub struct ChatStore {
    chats: HashMap<i64, Chat>,
    folders: Vec<(i32, String)>,
    main_position: usize,
    selected: ListKey,
    loading: HashSet<ListKey>,
    loaded: HashSet<ListKey>,
    failed: HashMap<ListKey, String>,
    offline: Option<&'static str>,
    users: HashMap<i64, String>,
    search: Option<Search>,
}

#[derive(Debug)]
struct Search {
    seq: u64,
    ids: Vec<i64>,
    loading: bool,
}

impl Default for ChatStore {
    fn default() -> Self {
        Self::new()
    }
}

impl ChatStore {
    pub fn new() -> Self {
        Self {
            chats: HashMap::new(),
            folders: Vec::new(),
            main_position: 0,
            selected: ListKey::Main,
            loading: HashSet::new(),
            loaded: HashSet::new(),
            failed: HashMap::new(),
            offline: None,
            users: HashMap::new(),
            search: None,
        }
    }

    /// Reads one TDLib message. Returns `true` when something on screen may change.
    /// Unknown updates and unexpected shapes are ignored.
    pub fn apply(&mut self, update: &Value) -> bool {
        match update["@type"].as_str().unwrap_or_default() {
            "updateNewChat" => self.new_chat(&update["chat"]),
            "updateChatTitle" => self.with_chat(update, |chat| {
                chat.title = text(&update["title"]);
            }),
            "updateChatPhoto" => self.with_chat(update, |chat| {
                chat.photo = Photo::from_json(&update["photo"], chat.photo.as_ref());
            }),
            "updateChatLastMessage" => self.with_chat(update, |chat| {
                chat.last = Last::from_json(&update["last_message"]);
                chat.positions = parse_positions(&update["positions"]);
            }),
            "updateChatPosition" => self.with_chat(update, |chat| {
                apply_position(&mut chat.positions, &update["position"]);
            }),
            "updateChatReadInbox" => self.with_chat(update, |chat| {
                chat.unread = update["unread_count"].as_i64().unwrap_or(0);
            }),
            "updateChatIsMarkedAsUnread" => self.with_chat(update, |chat| {
                chat.marked_unread = update["is_marked_as_unread"].as_bool().unwrap_or(false);
            }),
            "updateChatNotificationSettings" => self.with_chat(update, |chat| {
                chat.muted = is_muted(&update["notification_settings"]);
            }),
            "updateChatReadOutbox" => self.with_chat(update, |chat| {
                chat.read_outbox = update["last_read_outbox_message_id"].as_i64().unwrap_or(0);
            }),
            "updateUser" => self.set_user(&update["user"]),
            "updateChatFolders" => self.set_folders(update),
            "updateFile" => self.set_file(&update["file"]),
            "updateConnectionState" => {
                self.offline = match update["state"]["@type"].as_str().unwrap_or_default() {
                    "connectionStateWaitingForNetwork" => Some("Нет сети. Ждём подключения…"),
                    "connectionStateConnecting" | "connectionStateConnectingToProxy" => {
                        Some("Подключение…")
                    }
                    "connectionStateUpdating" => Some("Обновление…"),
                    _ => None,
                };
                true
            }
            _ => false,
        }
    }

    fn with_chat(&mut self, update: &Value, change: impl FnOnce(&mut Chat)) -> bool {
        let Some(chat) = update["chat_id"]
            .as_i64()
            .and_then(|id| self.chats.get_mut(&id))
        else {
            return false;
        };
        change(chat);
        true
    }

    fn new_chat(&mut self, chat: &Value) -> bool {
        let Some(id) = chat["id"].as_i64() else {
            return false;
        };
        let chat = Chat {
            kind: chat_kind(&chat["type"]),
            read_outbox: chat["last_read_outbox_message_id"].as_i64().unwrap_or(0),
            title: text(&chat["title"]),
            photo: Photo::from_json(&chat["photo"], None),
            last: Last::from_json(&chat["last_message"]),
            positions: parse_positions(&chat["positions"]),
            unread: chat["unread_count"].as_i64().unwrap_or(0),
            marked_unread: chat["is_marked_as_unread"].as_bool().unwrap_or(false),
            muted: is_muted(&chat["notification_settings"]),
        };
        self.chats.insert(id, chat);
        true
    }

    fn set_user(&mut self, user: &Value) -> bool {
        let Some(id) = user["id"].as_i64() else {
            return false;
        };
        let name = format!(
            "{} {}",
            user["first_name"].as_str().unwrap_or_default(),
            user["last_name"].as_str().unwrap_or_default()
        );
        let name = name.trim();
        let name = if name.is_empty() {
            "Пользователь"
        } else {
            name
        };
        self.users.insert(id, name.to_owned());
        true
    }

    /// Name of a user seen in an update.
    pub fn user_name(&self, user_id: i64) -> Option<&str> {
        self.users.get(&user_id).map(String::as_str)
    }

    pub fn title_of(&self, chat_id: i64) -> Option<&str> {
        self.chats.get(&chat_id).map(|chat| chat.title.as_str())
    }

    pub fn kind_of(&self, chat_id: i64) -> Option<ChatKind> {
        self.chats.get(&chat_id).map(|chat| chat.kind)
    }

    /// Id of the last of our messages that the other side has read.
    pub fn read_outbox_of(&self, chat_id: i64) -> i64 {
        self.chats.get(&chat_id).map_or(0, |chat| chat.read_outbox)
    }

    /// Starts or updates a search; an empty query ends it. `seq` tells results apart.
    pub fn set_query(&mut self, query: &str, seq: u64) {
        if query.trim().is_empty() {
            self.search = None;
            return;
        }
        let ids = self.search.take().map(|s| s.ids).unwrap_or_default();
        self.search = Some(Search {
            seq,
            ids,
            loading: true,
        });
    }

    pub fn is_searching(&self) -> bool {
        self.search.is_some()
    }

    /// Stores found chat ids if they belong to the latest query. `more` is
    /// true while other searches for the same query are still running.
    pub fn finish_search(&mut self, seq: u64, ids: Vec<i64>, more: bool) -> bool {
        match &mut self.search {
            Some(search) if search.seq == seq => {
                search.ids = ids;
                search.loading = more;
                true
            }
            _ => false,
        }
    }

    fn set_folders(&mut self, update: &Value) -> bool {
        let list = update["chat_folders"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        self.folders = list
            .iter()
            .filter_map(|folder| {
                let id = i32::try_from(folder["id"].as_i64()?).ok()?;
                let name = folder["name"]["text"]["text"].as_str().unwrap_or_default();
                let name = if name.is_empty() { "Папка" } else { name };
                Some((id, name.to_owned()))
            })
            .collect();
        let position = update["main_chat_list_position"].as_i64().unwrap_or(0);
        self.main_position = usize::try_from(position)
            .unwrap_or(0)
            .min(self.folders.len());
        if let ListKey::Folder(id) = self.selected
            && !self.folders.iter().any(|(known, _)| *known == id)
        {
            self.selected = ListKey::Main;
        }
        true
    }

    fn set_file(&mut self, file: &Value) -> bool {
        let Some(id) = file["id"].as_i64().and_then(|id| i32::try_from(id).ok()) else {
            return false;
        };
        let Some(path) = completed_path(&file["local"]) else {
            return false;
        };
        let mut changed = false;
        for photo in self
            .chats
            .values_mut()
            .filter_map(|chat| chat.photo.as_mut())
        {
            if photo.file_id == id && photo.path.as_deref() != Some(path.as_str()) {
                photo.path = Some(path.clone());
                changed = true;
            }
        }
        changed
    }

    fn tab_keys(&self) -> Vec<(ListKey, String)> {
        let mut tabs: Vec<(ListKey, String)> = self
            .folders
            .iter()
            .map(|(id, name)| (ListKey::Folder(*id), name.clone()))
            .collect();
        tabs.insert(
            self.main_position.min(tabs.len()),
            (ListKey::Main, "Все чаты".to_owned()),
        );
        tabs
    }

    /// Selects the tab with this index. Returns `true` if it exists.
    pub fn select(&mut self, index: usize) -> bool {
        match self.tab_keys().get(index) {
            Some((key, _)) => {
                self.selected = *key;
                true
            }
            None => false,
        }
    }

    /// The selected list, if nobody has started loading it yet. Marks it as loading.
    pub fn next_load(&mut self) -> Option<ListKey> {
        let key = self.selected;
        let busy = self.loading.contains(&key)
            || self.loaded.contains(&key)
            || self.failed.contains_key(&key);
        if busy {
            return None;
        }
        self.loading.insert(key);
        Some(key)
    }

    /// The loader for `key` ended: `Ok` when TDLib said everything is loaded.
    pub fn finish_load(&mut self, key: ListKey, result: Result<(), String>) {
        self.loading.remove(&key);
        match result {
            Ok(()) => {
                self.loaded.insert(key);
            }
            Err(message) => {
                self.failed.insert(key, message);
            }
        }
    }

    /// Forget the failure of the selected list so that [`Self::next_load`] tries again.
    pub fn retry(&mut self) {
        self.failed.remove(&self.selected);
    }

    /// Chats on screen: search results, or the selected list.
    fn visible_ids(&self) -> Vec<i64> {
        match &self.search {
            Some(search) => search
                .ids
                .iter()
                .copied()
                .filter(|id| self.chats.contains_key(id))
                .collect(),
            None => self.sorted_ids(),
        }
    }

    fn sorted_ids(&self) -> Vec<i64> {
        let mut found: Vec<(i64, i64)> = self
            .chats
            .iter()
            .filter_map(|(id, chat)| {
                let (order, _) = chat.positions.get(&self.selected)?;
                Some((*order, *id))
            })
            .collect();
        found.sort_unstable_by(|a, b| b.cmp(a));
        found.into_iter().map(|(_, id)| id).collect()
    }

    /// File ids of avatars among the first `limit` rows that still need downloading.
    /// Every file is returned once.
    pub fn take_downloads(&mut self, limit: usize) -> Vec<i32> {
        let mut wanted = Vec::new();
        for id in self.visible_ids().into_iter().take(limit) {
            let Some(photo) = self.chats.get_mut(&id).and_then(|chat| chat.photo.as_mut()) else {
                continue;
            };
            if photo.path.is_none() && !photo.requested {
                photo.requested = true;
                wanted.push(photo.file_id);
            }
        }
        wanted
    }

    fn row(&self, id: i64, now: i64, utc_offset: i32) -> Option<ChatRow> {
        let chat = self.chats.get(&id)?;
        let pinned = self.search.is_none()
            && chat
                .positions
                .get(&self.selected)
                .is_some_and(|(_, pinned)| *pinned);
        let unread = match (chat.unread, chat.marked_unread) {
            (count, _) if count > 0 => u32::try_from(count).unwrap_or(u32::MAX),
            (_, true) => 1,
            _ => 0,
        };
        Some(ChatRow {
            id,
            title: chat.title.clone(),
            preview: chat
                .last
                .as_ref()
                .map(|l| l.preview.clone())
                .unwrap_or_default(),
            time: chat
                .last
                .as_ref()
                .map(|l| time_text(l.date, now, utc_offset))
                .unwrap_or_default(),
            unread,
            pinned,
            muted: chat.muted,
            avatar_path: chat.photo.as_ref().and_then(|p| p.path.clone()),
        })
    }

    /// What to draw. `utc_offset` is the phone's offset from UTC in seconds.
    pub fn view(&self, now: i64, utc_offset: i32) -> ChatsView {
        let rows: Vec<ChatRow> = self
            .visible_ids()
            .into_iter()
            .filter_map(|id| self.row(id, now, utc_offset))
            .collect();

        let status = if let Some(search) = &self.search {
            if !rows.is_empty() {
                ListStatus::Ready
            } else if search.loading {
                ListStatus::Loading
            } else {
                ListStatus::Empty
            }
        } else if let Some(message) = self.failed.get(&self.selected) {
            ListStatus::Failed(message.clone())
        } else if !rows.is_empty() {
            ListStatus::Ready
        } else if self.loaded.contains(&self.selected) {
            ListStatus::Empty
        } else {
            ListStatus::Loading
        };
        let tabs = if self.search.is_some() {
            Vec::new()
        } else {
            self.tab_keys()
                .into_iter()
                .map(|(key, name)| TabView {
                    name,
                    selected: key == self.selected,
                })
                .collect()
        };
        ChatsView {
            tabs,
            rows,
            status,
            offline: self.offline.map(str::to_owned),
            searching: self.search.is_some(),
        }
    }
}

impl Photo {
    fn from_json(value: &Value, old: Option<&Self>) -> Option<Self> {
        let small = value.get("small")?;
        let file_id = i32::try_from(small["id"].as_i64()?).ok()?;
        let same = old.filter(|photo| photo.file_id == file_id);
        Some(Self {
            file_id,
            path: completed_path(&small["local"]).or_else(|| same.and_then(|p| p.path.clone())),
            requested: same.is_some_and(|photo| photo.requested),
        })
    }
}

impl Last {
    fn from_json(message: &Value) -> Option<Self> {
        message.as_object()?;
        Some(Self {
            date: message["date"].as_i64().unwrap_or(0),
            preview: preview_text(
                &message["content"],
                message["is_outgoing"].as_bool().unwrap_or(false),
            ),
        })
    }
}

fn completed_path(local: &Value) -> Option<String> {
    let path = local["path"].as_str().filter(|path| !path.is_empty())?;
    local["is_downloading_completed"]
        .as_bool()
        .unwrap_or(false)
        .then(|| path.to_owned())
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

/// TDLib sends `int64` as a string, but be ready for a number too.
fn int64(value: &Value) -> i64 {
    value
        .as_i64()
        .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
        .unwrap_or(0)
}

fn list_key(list: &Value) -> Option<ListKey> {
    match list["@type"].as_str()? {
        "chatListMain" => Some(ListKey::Main),
        "chatListFolder" => {
            let id = i32::try_from(list["chat_folder_id"].as_i64()?).ok()?;
            Some(ListKey::Folder(id))
        }
        _ => None,
    }
}

fn apply_position(positions: &mut HashMap<ListKey, (i64, bool)>, position: &Value) {
    let Some(key) = list_key(&position["list"]) else {
        return;
    };
    let order = int64(&position["order"]);
    if order == 0 {
        positions.remove(&key);
    } else {
        positions.insert(
            key,
            (order, position["is_pinned"].as_bool().unwrap_or(false)),
        );
    }
}

fn parse_positions(positions: &Value) -> HashMap<ListKey, (i64, bool)> {
    let mut result = HashMap::new();
    for position in positions.as_array().map_or(&[][..], Vec::as_slice) {
        apply_position(&mut result, position);
    }
    result
}

fn is_muted(settings: &Value) -> bool {
    !settings["use_default_mute_for"].as_bool().unwrap_or(true)
        && settings["mute_for"].as_i64().unwrap_or(0) > 0
}

fn chat_kind(kind: &Value) -> ChatKind {
    match kind["@type"].as_str().unwrap_or_default() {
        "chatTypeBasicGroup" => ChatKind::Group,
        "chatTypeSupergroup" if kind["is_channel"].as_bool().unwrap_or(false) => ChatKind::Channel,
        "chatTypeSupergroup" => ChatKind::Group,
        _ => ChatKind::Private,
    }
}

fn one_line(text: &str) -> String {
    let joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if joined.chars().count() > PREVIEW_CHARS {
        let cut: String = joined.chars().take(PREVIEW_CHARS).collect();
        format!("{cut}…")
    } else {
        joined
    }
}

/// A short line for the chat list, from `MessageContent`.
pub fn preview_text(content: &Value, outgoing: bool) -> String {
    let body = content_text(content, false);
    if outgoing && !body.is_empty() {
        format!("Вы: {body}")
    } else {
        body
    }
}

/// Text of a message: the text itself, or a label with the caption for media.
/// With `full` the line breaks and the length are kept (for the conversation).
pub fn content_text(content: &Value, full: bool) -> String {
    let squash = |text: &str| {
        if full {
            text.trim().to_owned()
        } else {
            one_line(text)
        }
    };
    let caption = squash(content["caption"]["text"].as_str().unwrap_or_default());
    let labeled = |name: &str| {
        if caption.is_empty() {
            name.to_owned()
        } else {
            format!("{name}: {caption}")
        }
    };
    match content["@type"].as_str().unwrap_or_default() {
        "" => String::new(),
        "messageText" => squash(content["text"]["text"].as_str().unwrap_or_default()),
        "messagePhoto" => labeled("Фото"),
        "messageVideo" => labeled("Видео"),
        "messageDocument" => labeled("Документ"),
        "messageAudio" => labeled("Аудио"),
        "messageAnimation" => labeled("GIF"),
        "messageVoiceNote" => labeled("Голосовое сообщение"),
        "messageVideoNote" => "Видеосообщение".to_owned(),
        "messageSticker" => "Стикер".to_owned(),
        "messageLocation" => "Геопозиция".to_owned(),
        "messageContact" => "Контакт".to_owned(),
        "messagePoll" => "Опрос".to_owned(),
        "messageCall" => "Звонок".to_owned(),
        "messagePinMessage" => "Закреплено сообщение".to_owned(),
        "messageChatAddMembers" | "messageChatJoinByLink" => "Новые участники".to_owned(),
        _ => "Сообщение".to_owned(),
    }
}

/// Time of a message in a conversation: the clock, with the date if not today.
pub fn message_time_text(date: i64, now: i64, utc_offset: i32) -> String {
    if date <= 0 {
        return String::new();
    }
    let offset = i64::from(utc_offset);
    let seconds = (date + offset).rem_euclid(86_400);
    let clock = format!("{:02}:{:02}", seconds / 3600, seconds % 3600 / 60);
    if (date + offset).div_euclid(86_400) == (now + offset).div_euclid(86_400) {
        return clock;
    }
    let (year, month, day) = civil_from_days((date + offset).div_euclid(86_400));
    let (this_year, _, _) = civil_from_days((now + offset).div_euclid(86_400));
    if year == this_year {
        format!("{day:02}.{month:02} {clock}")
    } else {
        format!("{day:02}.{month:02}.{year} {clock}")
    }
}

/// Time of the last message: clock today, "Вчера", then day and month, then with the year.
pub fn time_text(date: i64, now: i64, utc_offset: i32) -> String {
    if date <= 0 {
        return String::new();
    }
    let offset = i64::from(utc_offset);
    let day = (date + offset).div_euclid(86_400);
    let today = (now + offset).div_euclid(86_400);
    if day == today {
        let seconds = (date + offset).rem_euclid(86_400);
        return format!("{:02}:{:02}", seconds / 3600, seconds % 3600 / 60);
    }
    if day == today - 1 {
        return "Вчера".to_owned();
    }
    let (year, month, date_of_month) = civil_from_days(day);
    let (this_year, _, _) = civil_from_days(today);
    if year == this_year {
        format!("{date_of_month:02}.{month:02}")
    } else {
        format!("{date_of_month:02}.{month:02}.{year}")
    }
}

/// Days since 1970-01-01 to (year, month, day), proleptic Gregorian calendar.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// Reads `+0400` or `-0330` (the output of `date +%z`) as seconds.
pub fn parse_utc_offset(text: &str) -> Option<i32> {
    let text = text.trim();
    let sign = match text.chars().next()? {
        '+' => 1,
        '-' => -1,
        _ => return None,
    };
    let hours: i32 = text.get(1..3)?.parse().ok()?;
    let minutes: i32 = text.get(3..5)?.parse().ok()?;
    (text.len() == 5 && hours < 24 && minutes < 60).then_some(sign * (hours * 3600 + minutes * 60))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const NOW: i64 = 1_797_221_520; // 2026-12-14 04:12 UTC
    const SAMARA: i32 = 4 * 3600;

    fn position(list: &Value, order: &str, pinned: bool) -> Value {
        json!({"@type": "chatPosition", "list": list, "order": order, "is_pinned": pinned})
    }

    fn main_list() -> Value {
        json!({"@type": "chatListMain"})
    }

    fn new_chat(id: i64, title: &str, order: &str) -> Value {
        json!({
            "@type": "updateNewChat",
            "chat": {
                "@type": "chat", "id": id, "title": title, "unread_count": 0,
                "positions": [position(&main_list(), order, false)],
                "notification_settings": {"use_default_mute_for": true, "mute_for": 0},
                "last_message": {
                    "@type": "message", "date": 1_797_226_200_i64, "is_outgoing": false,
                    "content": {"@type": "messageText", "text": {"text": "привет"}}
                }
            }
        })
    }

    fn titles(store: &ChatStore) -> Vec<String> {
        store
            .view(NOW, SAMARA)
            .rows
            .into_iter()
            .map(|r| r.title)
            .collect()
    }

    #[test]
    fn sorts_by_order_and_follows_position_updates() {
        let mut store = ChatStore::new();
        assert!(store.apply(&new_chat(1, "A", "100")));
        assert!(store.apply(&new_chat(2, "B", "300")));
        assert!(store.apply(&new_chat(3, "C", "200")));
        assert_eq!(titles(&store), ["B", "C", "A"]);

        store.apply(&json!({
            "@type": "updateChatPosition", "chat_id": 1,
            "position": position(&main_list(), "900", true)
        }));
        let view = store.view(NOW, SAMARA);
        assert_eq!(view.rows[0].title, "A");
        assert!(view.rows[0].pinned);

        store.apply(&json!({
            "@type": "updateChatPosition", "chat_id": 2,
            "position": position(&main_list(), "0", false)
        }));
        assert_eq!(titles(&store), ["A", "C"]);
    }

    #[test]
    fn last_message_update_reorders_and_changes_preview() {
        let mut store = ChatStore::new();
        store.apply(&new_chat(1, "A", "100"));
        store.apply(&new_chat(2, "B", "200"));
        store.apply(&json!({
            "@type": "updateChatLastMessage", "chat_id": 1,
            "last_message": {
                "date": 1_797_226_200_i64, "is_outgoing": true,
                "content": {"@type": "messagePhoto", "caption": {"text": "вид"}}
            },
            "positions": [position(&main_list(), "500", false)]
        }));
        let view = store.view(NOW, SAMARA);
        assert_eq!(view.rows[0].title, "A");
        assert_eq!(view.rows[0].preview, "Вы: Фото: вид");
        assert_eq!(view.rows[0].time, "09:30");
    }

    #[test]
    fn unread_mute_and_marked_unread() {
        let mut store = ChatStore::new();
        store.apply(&new_chat(1, "A", "100"));
        store.apply(&json!({"@type": "updateChatReadInbox", "chat_id": 1, "unread_count": 7}));
        store.apply(&json!({
            "@type": "updateChatNotificationSettings", "chat_id": 1,
            "notification_settings": {"use_default_mute_for": false, "mute_for": 3600}
        }));
        let row = store.view(NOW, SAMARA).rows.remove(0);
        assert_eq!((row.unread, row.muted), (7, true));

        store.apply(&json!({"@type": "updateChatReadInbox", "chat_id": 1, "unread_count": 0}));
        store.apply(&json!({"@type": "updateChatIsMarkedAsUnread", "chat_id": 1, "is_marked_as_unread": true}));
        assert_eq!(store.view(NOW, SAMARA).rows[0].unread, 1);
    }

    #[test]
    fn folders_tabs_and_selection() {
        let mut store = ChatStore::new();
        let folder = json!({"@type": "chatListFolder", "chat_folder_id": 5});
        store.apply(&json!({
            "@type": "updateNewChat",
            "chat": {"id": 1, "title": "A", "positions": [
                position(&main_list(), "100", false), position(&folder, "50", true)]}
        }));
        store.apply(&new_chat(2, "B", "200"));
        store.apply(&json!({
            "@type": "updateChatFolders", "main_chat_list_position": 1,
            "chat_folders": [{"id": 5, "name": {"text": {"text": "Работа"}}}]
        }));
        let names: Vec<_> = store
            .view(NOW, SAMARA)
            .tabs
            .into_iter()
            .map(|t| t.name)
            .collect();
        assert_eq!(names, ["Работа", "Все чаты"]);

        assert!(store.select(0));
        assert_eq!(titles(&store), ["A"]);
        assert!(store.view(NOW, SAMARA).rows[0].pinned);
        assert!(!store.select(9));

        // The folder disappears: back to the main list.
        store.apply(&json!({"@type": "updateChatFolders", "main_chat_list_position": 0, "chat_folders": []}));
        assert_eq!(titles(&store), ["B", "A"]);
    }

    #[test]
    fn avatars_are_requested_once_and_filled_by_update_file() {
        let mut store = ChatStore::new();
        store.apply(&json!({
            "@type": "updateNewChat",
            "chat": {"id": 1, "title": "A", "positions": [position(&main_list(), "100", false)],
                "photo": {"small": {"id": 42, "local": {"path": "", "is_downloading_completed": false}}}}
        }));
        assert_eq!(store.take_downloads(10), [42]);
        assert!(store.take_downloads(10).is_empty());
        assert_eq!(store.view(NOW, SAMARA).rows[0].avatar_path, None);

        assert!(store.apply(&json!({
            "@type": "updateFile",
            "file": {"id": 42, "local": {"path": "/a/42.jpg", "is_downloading_completed": true}}
        })));
        assert_eq!(
            store.view(NOW, SAMARA).rows[0].avatar_path.as_deref(),
            Some("/a/42.jpg")
        );
        // An unfinished download is not shown.
        assert!(!store.apply(&json!({
            "@type": "updateFile",
            "file": {"id": 43, "local": {"path": "/a/43.jpg", "is_downloading_completed": false}}
        })));
    }

    #[test]
    fn load_status_transitions() {
        let mut store = ChatStore::new();
        assert_eq!(store.view(NOW, 0).status, ListStatus::Loading);
        assert_eq!(store.next_load(), Some(ListKey::Main));
        assert_eq!(store.next_load(), None, "already loading");

        store.finish_load(ListKey::Main, Err("сеть".into()));
        assert_eq!(store.view(NOW, 0).status, ListStatus::Failed("сеть".into()));
        assert_eq!(store.next_load(), None, "no automatic retry");
        store.retry();
        assert_eq!(store.next_load(), Some(ListKey::Main));

        store.finish_load(ListKey::Main, Ok(()));
        assert_eq!(store.view(NOW, 0).status, ListStatus::Empty);
        store.apply(&new_chat(1, "A", "1"));
        assert_eq!(store.view(NOW, 0).status, ListStatus::Ready);
    }

    #[test]
    fn connection_banner_and_unknown_updates() {
        let mut store = ChatStore::new();
        store.apply(&json!({"@type": "updateConnectionState", "state": {"@type": "connectionStateWaitingForNetwork"}}));
        assert!(store.view(NOW, 0).offline.is_some());
        store.apply(
            &json!({"@type": "updateConnectionState", "state": {"@type": "connectionStateReady"}}),
        );
        assert_eq!(store.view(NOW, 0).offline, None);

        assert!(!store.apply(&json!({"@type": "updateSomethingNew"})));
        assert!(!store.apply(&json!({"@type": "updateChatTitle", "chat_id": 999, "title": "x"})));
        assert!(!store.apply(&json!(7)));
        assert!(!store.apply(&json!({"@type": "updateNewChat", "chat": {"title": "no id"}})));
    }

    #[test]
    fn previews() {
        let text = json!({"@type": "messageText", "text": {"text": "  две\n  строки  "}});
        assert_eq!(preview_text(&text, false), "две строки");
        assert_eq!(preview_text(&text, true), "Вы: две строки");
        assert_eq!(
            preview_text(&json!({"@type": "messageSticker"}), false),
            "Стикер"
        );
        assert_eq!(
            preview_text(&json!({"@type": "messageFromTheFuture"}), false),
            "Сообщение"
        );
        assert_eq!(preview_text(&json!({}), true), "");
        let long = json!({"@type": "messageText", "text": {"text": "я".repeat(200)}});
        assert_eq!(
            preview_text(&long, false).chars().count(),
            PREVIEW_CHARS + 1
        );
    }

    #[test]
    fn time_labels() {
        assert_eq!(time_text(1_797_226_200, NOW, SAMARA), "09:30");
        assert_eq!(
            time_text(1_797_195_600, NOW, SAMARA),
            "01:00",
            "21:00 UTC is already today in UTC+4"
        );
        assert_eq!(time_text(1_797_156_000, NOW, SAMARA), "Вчера");
        assert_eq!(time_text(1_772_452_800, NOW, SAMARA), "02.03");
        assert_eq!(time_text(1_767_182_400, NOW, SAMARA), "31.12.2025");
        assert_eq!(time_text(0, NOW, SAMARA), "");
    }

    #[test]
    fn full_text_keeps_line_breaks() {
        let text = json!({"@type": "messageText", "text": {"text": "раз\nдва"}});
        assert_eq!(content_text(&text, true), "раз\nдва");
        assert_eq!(content_text(&text, false), "раз два");
        let long = json!({"@type": "messageText", "text": {"text": "я".repeat(300)}});
        assert_eq!(content_text(&long, true).chars().count(), 300);
    }

    #[test]
    fn message_times() {
        assert_eq!(message_time_text(1_797_226_200, NOW, SAMARA), "09:30");
        assert_eq!(message_time_text(1_797_156_000, NOW, SAMARA), "13.12 14:00");
        assert_eq!(
            message_time_text(1_767_182_400, NOW, SAMARA),
            "31.12.2025 16:00"
        );
    }

    #[test]
    fn search_replaces_the_list_and_ignores_stale_results() {
        let mut store = ChatStore::new();
        store.apply(&new_chat(1, "Alpha", "100"));
        store.apply(&new_chat(2, "Beta", "200"));
        store.apply(&json!({"@type": "updateNewChat", "chat": {"id": 3, "title": "Канал", "type": {"@type": "chatTypeSupergroup", "is_channel": true}}}));

        store.set_query("al", 1);
        let view = store.view(NOW, 0);
        assert!(view.searching && view.tabs.is_empty());
        assert_eq!(view.status, ListStatus::Loading);

        store.set_query("alp", 2);
        assert!(!store.finish_search(1, vec![1], false), "stale answer");
        assert!(store.finish_search(2, vec![1, 3, 99], false));
        let view = store.view(NOW, 0);
        let titles: Vec<_> = view.rows.iter().map(|r| r.title.as_str()).collect();
        assert_eq!(titles, ["Alpha", "Канал"], "unknown ids are skipped");
        assert_eq!(store.kind_of(3), Some(ChatKind::Channel));

        store.set_query("zzz", 3);
        store.finish_search(3, vec![], false);
        assert_eq!(store.view(NOW, 0).status, ListStatus::Empty);

        store.set_query("  ", 4);
        assert!(!store.is_searching());
        assert_eq!(titles(&store), ["Beta", "Alpha"]);
    }

    #[test]
    fn user_names_and_read_outbox() {
        let mut store = ChatStore::new();
        store.apply(&json!({"@type": "updateUser", "user": {"id": 5, "first_name": "Иван", "last_name": "Петров"}}));
        assert_eq!(store.user_name(5), Some("Иван Петров"));
        store.apply(
            &json!({"@type": "updateUser", "user": {"id": 6, "first_name": "", "last_name": ""}}),
        );
        assert_eq!(store.user_name(6), Some("Пользователь"));
        store.apply(&new_chat(1, "A", "1"));
        store.apply(&json!({"@type": "updateChatReadOutbox", "chat_id": 1, "last_read_outbox_message_id": 77}));
        assert_eq!(store.read_outbox_of(1), 77);
        assert_eq!(store.read_outbox_of(404), 0);
    }

    #[test]
    fn utc_offset_parsing() {
        assert_eq!(parse_utc_offset("+0400\n"), Some(14_400));
        assert_eq!(parse_utc_offset("-0330"), Some(-12_600));
        assert_eq!(parse_utc_offset("0400"), None);
        assert_eq!(parse_utc_offset("+04"), None);
        assert_eq!(parse_utc_offset("+9900"), None);
        assert_eq!(parse_utc_offset(""), None);
    }
}
