//! One bounded raw Bot API request per call. Errors never retain token URLs.
use crate::{
    clock::Clock,
    config::{Settings, TelegramSecrets},
    providers::DeliveryCertainty,
    retry::{self, Failure, FailureKind},
};
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{io::Read, sync::Arc, time::Duration};

#[derive(Clone, Serialize)]
pub struct TelegramError {
    pub code: &'static str,
    pub failure: Failure,
    pub http_status: Option<u16>,
    pub retry_after_invalid: bool,
    pub body_complete: bool,
    pub bytes_observed: usize,
    #[serde(skip)]
    pub raw: Vec<u8>,
}
impl std::fmt::Debug for TelegramError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TelegramError")
            .field("code", &self.code)
            .field("failure", &self.failure)
            .field("http_status", &self.http_status)
            .field("body_complete", &self.body_complete)
            .finish_non_exhaustive()
    }
}
impl std::fmt::Display for TelegramError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Telegram {}", self.code)
    }
}
impl std::error::Error for TelegramError {}
impl TelegramError {
    pub fn new(code: &'static str, kind: FailureKind, certainty: DeliveryCertainty) -> Self {
        Self {
            code,
            failure: Failure {
                kind,
                certainty,
                retry_after: None,
                reset_at: None,
            },
            http_status: None,
            retry_after_invalid: false,
            body_complete: false,
            bytes_observed: 0,
            raw: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SentMessage {
    pub message_id: i64,
    pub date: i64,
    pub payload_hash: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Identity {
    pub bot_id: i64,
    pub destination: String,
}
#[derive(Debug, Clone)]
pub struct UpdateBatch {
    pub updates: Vec<Value>,
}

/// The bot menu, exactly the slash commands the interactive handler
/// implements (`interactive::parse_command`). Asserted with
/// `setMyCommands` at setup so a stale BotFather list in the scopes
/// and languages below is replaced (see `assert_bot_menu` for the
/// exact coverage and its limits).
pub(crate) const BOT_COMMANDS: [(&str, &str); 4] = [
    (
        "status",
        "Controller, provider, budget, queue and next cycle",
    ),
    ("queue", "Drafts awaiting review"),
    ("cycle", "Queue a research cycle now"),
    ("cancel", "Cancel a pending edit or reject prompt"),
];

/// Only the entity shape this client sends: a non-empty array of
/// `code` entities whose UTF-16 offset/length spans lie inside the
/// text. Anything else is rejected before dispatch instead of
/// earning a Telegram 400 on a durable outbox part.
fn valid_code_entities(text: &str, entities: &Value) -> bool {
    let units = text.encode_utf16().count() as u64;
    entities.as_array().is_some_and(|entities| {
        !entities.is_empty()
            && entities.iter().all(|entity| {
                entity["type"] == "code"
                    && entity["offset"].as_u64().is_some_and(|offset| {
                        entity["length"].as_u64().is_some_and(|length| {
                            length > 0 && offset.checked_add(length).is_some_and(|end| end <= units)
                        })
                    })
            })
    })
}

/// Scopes and languages the menu is asserted under. Telegram
/// resolves a private chat's menu from the `all_private_chats` scope
/// before the default scope, and by the client's language within a
/// scope; BotFather's `/setcommands` writes the private-chat scope.
/// Asserting only the default list therefore leaves a stale BotFather
/// menu shadowing it in the user's client indefinitely (observed
/// 2026-12-23: default correct, client still showing the old list).
/// Same commands in every scope/language combination.
pub(crate) const BOT_COMMAND_SCOPES: [Option<&str>; 2] = [None, Some("all_private_chats")];
pub(crate) const BOT_COMMAND_LANGUAGES: [Option<&str>; 3] = [None, Some("id"), Some("en")];
/// Scopes whose stale lists are deleted (W7): group scopes must not
/// advertise commands this bot only serves in the authorized private
/// chat, and a chat-specific list for that chat would shadow the
/// asserted `all_private_chats` menu. Deleting the chat scope makes
/// resolution fall back to the asserted list. The authorized-chat
/// scope is added at call time (it carries the chat id).
pub(crate) const BOT_COMMAND_DELETE_SCOPES: [&str; 2] =
    ["all_group_chats", "all_chat_administrators"];

pub(crate) fn bot_commands_body(scope: Option<Value>, language: Option<&str>) -> Value {
    let mut body = json!({
        "commands": BOT_COMMANDS
            .iter()
            .map(|(command, description)| json!({
                "command": command,
                "description": description,
            }))
            .collect::<Vec<_>>(),
    });
    if let Some(scope) = scope {
        body["scope"] = scope;
    }
    if let Some(language) = language {
        body["language_code"] = json!(language);
    }
    body
}

pub(crate) fn delete_commands_body(scope: Value, language: Option<&str>) -> Value {
    let mut body = json!({"scope": scope});
    if let Some(language) = language {
        body["language_code"] = json!(language);
    }
    body
}

/// Outcome of a setup whose identity/webhook checks passed. The bot
/// menu is cosmetic (W4): a menu failure is carried here for the
/// caller to record and retry on its own schedule instead of
/// blocking polling/sending, which the identity checks already
/// proved safe.
pub struct SetupOutcome {
    pub identity: Identity,
    pub menu_error: Option<TelegramError>,
}

pub(crate) fn safe_error_body(bytes: &[u8]) -> Vec<u8> {
    // Escaped strings and malformed JSON cannot be made safe by literal replacement.
    // The typed error keeps classification; provenance retains only a bounded receipt.
    json!({"redacted":true,"captured_bytes":bytes.len(),"captured_sha256":crate::domain::ids::content_hash(bytes)}).to_string().into_bytes()
}

#[derive(Clone)]
pub struct TelegramClient {
    http: Client,
    base: String,
    secrets: TelegramSecrets,
    clock: Arc<dyn Clock>,
    send_timeout: Duration,
    setup_timeout: Duration,
    poll_timeout: Duration,
    max_updates: usize,
}
impl std::fmt::Debug for TelegramClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TelegramClient([REDACTED])")
    }
}
impl TelegramClient {
    pub fn new(
        settings: &Settings,
        secrets: TelegramSecrets,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, TelegramError> {
        Self::construct(settings, secrets, clock, "https://api.telegram.org".into())
    }
    fn construct(
        settings: &Settings,
        secrets: TelegramSecrets,
        clock: Arc<dyn Clock>,
        base: String,
    ) -> Result<Self, TelegramError> {
        let http = Client::builder()
            .connect_timeout(Duration::from_secs(settings.http.connect_timeout_seconds))
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .no_proxy()
            .build()
            .map_err(|_| {
                TelegramError::new(
                    "CLIENT_UNAVAILABLE",
                    FailureKind::Transport,
                    DeliveryCertainty::NotDispatched,
                )
            })?;
        Ok(Self {
            http,
            base,
            secrets,
            clock,
            send_timeout: Duration::from_secs(settings.http.telegram_send_timeout_seconds),
            setup_timeout: Duration::from_secs(settings.http.telegram_setup_timeout_seconds),
            poll_timeout: Duration::from_secs(settings.http.telegram_poll_timeout_seconds),
            max_updates: settings.http.telegram_updates_max_bytes,
        })
    }
    #[cfg(test)]
    pub(crate) fn loopback(
        settings: &Settings,
        secrets: TelegramSecrets,
        clock: Arc<dyn Clock>,
        base: String,
    ) -> Self {
        let url = reqwest::Url::parse(&base).unwrap();
        assert_eq!(url.scheme(), "http");
        assert_eq!(url.host_str(), Some("127.0.0.1"));
        Self::construct(settings, secrets, clock, base).unwrap()
    }
    pub fn destination(&self) -> String {
        self.secrets.fingerprint()
    }
    pub(crate) fn chat(&self) -> i64 {
        self.secrets.chat
    }

    fn request(
        &self,
        method: &'static str,
        body: Value,
        timeout: Duration,
        sending: bool,
    ) -> Result<Value, TelegramError> {
        self.request_until(method, body, timeout, sending, None)
    }
    fn request_until(
        &self,
        method: &'static str,
        body: Value,
        timeout: Duration,
        sending: bool,
        expires_at: Option<i64>,
    ) -> Result<Value, TelegramError> {
        let certainty = if sending {
            DeliveryCertainty::OutcomeUnknown
        } else {
            DeliveryCertainty::NotDispatched
        };
        let request = self
            .http
            .post(format!(
                "{}/bot{}/{method}",
                self.base,
                self.secrets.token.expose()
            ))
            .timeout(timeout)
            .json(&body);
        if expires_at.is_some_and(|expires| self.clock.now_utc().timestamp_millis() >= expires) {
            return Err(TelegramError::new(
                "DELIVERY_EXPIRED",
                FailureKind::InvalidInput,
                DeliveryCertainty::NotDispatched,
            ));
        }
        let mut response = request.send().map_err(|e| {
            TelegramError::new(
                if e.is_timeout() {
                    "TIMEOUT"
                } else {
                    "TRANSPORT"
                },
                if e.is_timeout() {
                    FailureKind::Timeout
                } else {
                    FailureKind::Transport
                },
                certainty,
            )
        })?;
        let status = response.status().as_u16();
        let now = self.clock.now_utc();
        let header = response.headers().get(reqwest::header::RETRY_AFTER);
        let header_due = header
            .and_then(|h| h.to_str().ok())
            .and_then(|h| retry::parse_retry_after(h, now));
        let invalid = header.is_some() && header_due.is_none();
        let limit = if method == "getUpdates" {
            self.max_updates
        } else {
            65536
        };
        let mut bytes = Vec::new();
        let complete = response
            .by_ref()
            .take(limit as u64 + 1)
            .read_to_end(&mut bytes)
            .is_ok()
            && bytes.len() <= limit;
        let observed = bytes.len();
        bytes.truncate(limit);
        // Telegram may echo a token or destination in error descriptions. Retain only
        // bounded, redacted diagnostics; never format a reqwest error or remote description.
        let safe = safe_error_body(&bytes);
        let mut error = TelegramError::new(
            "MALFORMED_RESPONSE",
            FailureKind::MalformedResponse,
            certainty,
        );
        error.http_status = Some(status);
        error.retry_after_invalid = invalid;
        error.failure.retry_after = header_due;
        error.body_complete = complete;
        error.bytes_observed = observed;
        error.raw = safe;
        if !complete {
            return Err(error);
        }
        let value: Value = serde_json::from_slice(&bytes).map_err(|_| error.clone())?;
        if status >= 500 {
            error.code = "SERVICE_UNAVAILABLE";
            error.failure.kind = FailureKind::Http(status);
            return Err(error);
        }
        if value["ok"] == false {
            let code = value["error_code"]
                .as_u64()
                .and_then(|c| u16::try_from(c).ok())
                .unwrap_or(status);
            error.code = "REJECTED";
            if matches!(method, "editMessageText" | "editMessageReplyMarkup")
                && code == 400
                && value["description"]
                    .as_str()
                    .is_some_and(|description| description.contains("message is not modified"))
            {
                error.code = "MESSAGE_NOT_MODIFIED";
            }
            error.failure.kind = match code {
                429 => FailureKind::FloodControl,
                409 => FailureKind::WebhookConflict,
                other => FailureKind::Http(other),
            };
            error.failure.certainty = DeliveryCertainty::ResponseReceived;
            let parameter = value["parameters"]["retry_after"]
                .as_u64()
                .and_then(|s| i64::try_from(s).ok())
                .filter(|s| *s <= i64::MAX / 1000)
                .and_then(|s| now.checked_add_signed(chrono::TimeDelta::seconds(s)));
            error.retry_after_invalid |=
                value["parameters"].get("retry_after").is_some() && parameter.is_none();
            error.failure.retry_after = header_due.into_iter().chain(parameter).max();
            // Only a documented parsed rejection proves a send was rejected.
            if sending && !matches!(code, 400 | 401 | 403 | 429) {
                error.failure.certainty = DeliveryCertainty::OutcomeUnknown;
                error.failure.kind = FailureKind::MalformedResponse;
            }
            return Err(error);
        }
        if !(200..300).contains(&status) || value["ok"] != true || value.get("result").is_none() {
            return Err(error);
        }
        Ok(value["result"].clone())
    }
    /// Strict setup: identity, private-chat, and webhook checks plus
    /// the bot-menu assertion; any failure is an error. Kept for
    /// callers that want all-or-nothing; the controller uses
    /// `setup_with_menu` so a cosmetic menu failure cannot block
    /// polling/sending (W4).
    pub fn setup(&self) -> Result<Identity, TelegramError> {
        let outcome = self.setup_with_menu()?;
        match outcome.menu_error {
            Some(error) => Err(error),
            None => Ok(outcome.identity),
        }
    }
    /// Setup with a degradable menu leg: identity/private-chat/
    /// webhook failures still error (they gate safety), a menu
    /// failure returns inside the outcome for recording + retry.
    pub fn setup_with_menu(&self) -> Result<SetupOutcome, TelegramError> {
        let me = self.request("getMe", json!({}), self.setup_timeout, false)?;
        let bot_id = me["id"]
            .as_i64()
            .filter(|id| *id > 0)
            .filter(|_| me["is_bot"] == true)
            .ok_or_else(|| {
                TelegramError::new(
                    "BOT_IDENTITY_INVALID",
                    FailureKind::InvalidInput,
                    DeliveryCertainty::ResponseReceived,
                )
            })?;
        let chat = self.request(
            "getChat",
            json!({"chat_id": self.secrets.chat}),
            self.setup_timeout,
            false,
        )?;
        if chat["id"].as_i64() != Some(self.secrets.chat) || chat["type"] != "private" {
            return Err(TelegramError::new(
                "PRIVATE_RECIPIENT_REQUIRED",
                FailureKind::InvalidInput,
                DeliveryCertainty::ResponseReceived,
            ));
        }
        let webhook = self.request("getWebhookInfo", json!({}), self.setup_timeout, false)?;
        if webhook["url"].as_str() != Some("") {
            return Err(TelegramError::new(
                "WEBHOOK_CONFLICT",
                FailureKind::WebhookConflict,
                DeliveryCertainty::ResponseReceived,
            ));
        }
        // The menu leg is cosmetic: its failure degrades to a
        // recorded stale-menu state with its own retry schedule
        // (W4), never a setup block. Identity/webhook failures
        // above still block, as they gate safety.
        Ok(SetupOutcome {
            identity: Identity {
                bot_id,
                destination: self.destination(),
            },
            menu_error: self.assert_bot_menu().err(),
        })
    }
    /// Assert the bot menu, idempotently: `setMyCommands` in the
    /// default and `all_private_chats` scopes, each in the
    /// none/id/en languages (the 6 combinations a client for this
    /// operator can resolve first), then `deleteMyCommands` for the
    /// group/administrator scopes and for the authorized chat
    /// itself, in the same languages, so a stale chat-specific or
    /// group list cannot shadow or outlive the asserted menu (W7).
    /// Coverage limit, stated plainly: language lists outside
    /// none/id/en and chat-specific lists for other chats cannot be
    /// enumerated through the Bot API and may survive; they can only
    /// affect a client resolving exactly that language/chat, and no
    /// command they advertise gains any authority (the interactive
    /// handler authorizes every update independently).
    pub fn assert_bot_menu(&self) -> Result<(), TelegramError> {
        for scope in BOT_COMMAND_SCOPES {
            for language in BOT_COMMAND_LANGUAGES {
                let commands = self.request(
                    "setMyCommands",
                    bot_commands_body(scope.map(|scope| json!({"type": scope})), language),
                    self.setup_timeout,
                    false,
                )?;
                if commands != true {
                    return Err(TelegramError::new(
                        "COMMANDS_UNCONFIRMED",
                        FailureKind::MalformedResponse,
                        DeliveryCertainty::ResponseReceived,
                    ));
                }
            }
        }
        let mut delete_scopes: Vec<Value> = BOT_COMMAND_DELETE_SCOPES
            .iter()
            .map(|scope| json!({"type": scope}))
            .collect();
        delete_scopes.push(json!({"type": "chat", "chat_id": self.secrets.chat}));
        for scope in delete_scopes {
            for language in BOT_COMMAND_LANGUAGES {
                let deleted = self.request(
                    "deleteMyCommands",
                    delete_commands_body(scope.clone(), language),
                    self.setup_timeout,
                    false,
                )?;
                if deleted != true {
                    return Err(TelegramError::new(
                        "COMMANDS_UNCONFIRMED",
                        FailureKind::MalformedResponse,
                        DeliveryCertainty::ResponseReceived,
                    ));
                }
            }
        }
        Ok(())
    }
    pub fn send(&self, text: &str) -> Result<SentMessage, TelegramError> {
        self.send_or_edit(text, None, None, None, None)
    }
    pub fn edit(&self, text: &str, message: i64) -> Result<SentMessage, TelegramError> {
        self.send_or_edit(text, Some(message), None, None, None)
    }
    /// Send a new message with an inline keyboard (`reply_markup`).
    pub fn send_with_markup(
        &self,
        text: &str,
        markup: Option<&Value>,
    ) -> Result<SentMessage, TelegramError> {
        self.send_or_edit(text, None, None, markup, None)
    }
    /// Edit a known message's text and keyboard in place. A `None`
    /// markup leaves the keyboard untouched; an empty inline keyboard
    /// removes the buttons.
    pub fn edit_with_markup(
        &self,
        text: &str,
        message: i64,
        markup: Option<&Value>,
    ) -> Result<SentMessage, TelegramError> {
        self.send_or_edit(text, Some(message), None, markup, None)
    }
    /// Replace only a known message's keyboard. "Message is not
    /// modified" is success, like text edits.
    pub fn edit_reply_markup(&self, message: i64, markup: &Value) -> Result<(), TelegramError> {
        let body =
            json!({"chat_id": self.secrets.chat, "message_id": message, "reply_markup": markup});
        match self.request("editMessageReplyMarkup", body, self.send_timeout, true) {
            Ok(_) => Ok(()),
            Err(error) if error.code == "MESSAGE_NOT_MODIFIED" => Ok(()),
            Err(error) => Err(error),
        }
    }
    /// Answer one callback query so the client spinner stops. `None`
    /// text answers silently (unauthorized or already explained).
    pub fn answer_callback(
        &self,
        callback_id: &str,
        text: Option<&str>,
    ) -> Result<(), TelegramError> {
        if callback_id.is_empty() || callback_id.len() > 128 {
            return Err(TelegramError::new(
                "PAYLOAD_INVALID",
                FailureKind::InvalidInput,
                DeliveryCertainty::NotDispatched,
            ));
        }
        let mut body = json!({"callback_query_id": callback_id});
        if let Some(text) = text {
            body["text"] = json!(text.chars().take(200).collect::<String>());
        }
        let value = self.request("answerCallbackQuery", body, self.send_timeout, true)?;
        if value != true {
            return Err(TelegramError::new(
                "UNCONFIRMED_MESSAGE",
                FailureKind::MalformedResponse,
                DeliveryCertainty::OutcomeUnknown,
            ));
        }
        Ok(())
    }
    /// Outbox send/edit: optional keyboard plus optional `entities`
    /// (the copy part's code entity). Entities never alter the text;
    /// the response text must still equal `text` byte for byte.
    pub(crate) fn send_before(
        &self,
        text: &str,
        message: Option<i64>,
        expires_at: i64,
        markup: Option<&Value>,
        entities: Option<&Value>,
    ) -> Result<SentMessage, TelegramError> {
        self.send_or_edit(text, message, Some(expires_at), markup, entities)
    }
    fn send_or_edit(
        &self,
        text: &str,
        message: Option<i64>,
        expires_at: Option<i64>,
        markup: Option<&Value>,
        entities: Option<&Value>,
    ) -> Result<SentMessage, TelegramError> {
        if !super::package::bounded(text)
            || entities.is_some_and(|entities| !valid_code_entities(text, entities))
        {
            return Err(TelegramError::new(
                "PAYLOAD_INVALID",
                FailureKind::InvalidInput,
                DeliveryCertainty::NotDispatched,
            ));
        }
        let mut body = json!({"chat_id": self.secrets.chat, "text": text, "link_preview_options": {"is_disabled": true}, "protect_content": false});
        if let Some(message) = message {
            body["message_id"] = json!(message);
        }
        if let Some(markup) = markup {
            body["reply_markup"] = markup.clone();
        }
        if let Some(entities) = entities {
            body["entities"] = entities.clone();
        }
        let value = match self.request_until(
            if message.is_some() {
                "editMessageText"
            } else {
                "sendMessage"
            },
            body,
            self.send_timeout,
            true,
            expires_at,
        ) {
            Ok(value) => value,
            Err(error) if error.code == "MESSAGE_NOT_MODIFIED" => {
                return Ok(SentMessage {
                    message_id: message.unwrap(),
                    date: self.clock.now_utc().timestamp(),
                    payload_hash: crate::domain::ids::content_hash(text.as_bytes()),
                })
            }
            Err(error) => return Err(error),
        };
        let id = value["message_id"].as_i64().filter(|id| *id > 0);
        let date = value["date"].as_i64().filter(|date| *date > 0);
        if id.is_none()
            || date.is_none()
            || value["chat"]["id"].as_i64() != Some(self.secrets.chat)
            || value["text"].as_str() != Some(text)
            || message.is_some_and(|expected| id != Some(expected))
        {
            return Err(TelegramError::new(
                "UNCONFIRMED_MESSAGE",
                FailureKind::MalformedResponse,
                DeliveryCertainty::OutcomeUnknown,
            ));
        }
        Ok(SentMessage {
            message_id: id.unwrap(),
            date: date.unwrap(),
            payload_hash: crate::domain::ids::content_hash(text.as_bytes()),
        })
    }
    pub fn poll(&self, offset: Option<i64>, once: bool) -> Result<UpdateBatch, TelegramError> {
        let seconds = if once {
            0
        } else {
            self.poll_timeout.as_secs().saturating_sub(10).min(50)
        };
        let mut body = json!({"timeout": seconds, "limit": 20, "allowed_updates": ["message", "callback_query"]});
        if let Some(offset) = offset {
            body["offset"] = json!(offset);
        }
        let value = self.request("getUpdates", body, self.poll_timeout, false)?;
        let updates = value
            .as_array()
            .filter(|updates| updates.len() <= 20)
            .ok_or_else(|| {
                TelegramError::new(
                    "MALFORMED_UPDATES",
                    FailureKind::MalformedResponse,
                    DeliveryCertainty::ResponseReceived,
                )
            })?;
        if updates.iter().any(|u| {
            u["update_id"]
                .as_i64()
                .is_none_or(|id| id < 0 || id == i64::MAX)
        }) {
            return Err(TelegramError::new(
                "MALFORMED_UPDATE_ID",
                FailureKind::MalformedResponse,
                DeliveryCertainty::ResponseReceived,
            ));
        }
        Ok(UpdateBatch {
            updates: updates.clone(),
        })
    }
}
