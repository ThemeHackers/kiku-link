//! Local LM Studio client (OpenAI-compatible `/v1/models` and
//! `/v1/chat/completions` endpoints).
//!
//! Runs on `ui-host`'s shared Tokio runtime and answers on a `oneshot`
//! channel so the GPUI window stays responsive. Uses `serde_json` directly
//! (no extra `reqwest` features) and disables the system HTTP proxy for
//! loopback addresses (`127.0.0.1`, `localhost`, `::1`).

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot};

/// Default LM Studio local server base URL
pub const DEFAULT_BASE_URL: &str = "http://127.0.0.1:1234";
/// Default Ollama OpenAI-compatible local server base URL
pub const OLLAMA_BASE_URL: &str = "http://127.0.0.1:11434";
/// Default llama.cpp (`llama-server`) local server base URL
pub const LLAMA_CPP_BASE_URL: &str = "http://127.0.0.1:8080";

const USER_AGENT: &str = concat!("kikulink-ui/", env!("CARGO_PKG_VERSION"));
const CONNECT_TIMEOUT: Duration = Duration::from_secs(6);
const MODELS_TIMEOUT: Duration = Duration::from_secs(8);
const CHAT_TIMEOUT: Duration = Duration::from_secs(120);

/// Parameters for a single non-streaming chat completion request
#[derive(Debug, Clone, PartialEq)]
pub struct ChatRequest {
    /// Server base URL (empty defaults to [`DEFAULT_BASE_URL`])
    pub base_url: String,
    /// Optional Bearer API key for OpenAI-compatible endpoints / proxies
    pub api_key: String,
    /// Model id (empty auto-selects the first loaded chat model from `/v1/models`)
    pub model: String,
    pub system: String,
    pub user: String,
    pub temperature: f32,
    pub max_tokens: u32,
}

/// Successful completion reply from LM Studio
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatReply {
    /// Model id reported by the server (or the requested id if omitted)
    pub model: String,
    /// Cleaned assistant text (reasoning `<think>` tags removed when followed by an answer)
    pub content: String,
}

/// Structured errors returned by the LM Studio client
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LmStudioError {
    InvalidUrl(String),
    Unreachable(String),
    NoModelLoaded,
    HttpStatus { status: u16, detail: String },
    BadResponse(String),
    EmptyReply,
}

impl fmt::Display for LmStudioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LmStudioError::InvalidUrl(u) => write!(f, "invalid LM Studio URL: {u}"),
            LmStudioError::Unreachable(e) => write!(f, "could not reach LM Studio: {e}"),
            LmStudioError::NoModelLoaded => write!(f, "no model is loaded in LM Studio"),
            LmStudioError::HttpStatus { status, detail } => {
                if detail.is_empty() {
                    write!(f, "LM Studio returned HTTP {status}")
                } else {
                    write!(f, "LM Studio returned HTTP {status}: {detail}")
                }
            }
            LmStudioError::BadResponse(e) => write!(f, "unexpected response from LM Studio: {e}"),
            LmStudioError::EmptyReply => write!(f, "LM Studio returned an empty reply"),
        }
    }
}

impl std::error::Error for LmStudioError {}

/// Normalizes a user-supplied base URL:
/// - empty / whitespace -> `http://127.0.0.1:1234`
/// - strips trailing `/` and accidental `/v1` suffix
/// - validates `http://` or `https://` with a host
pub fn normalize_base_url(raw: &str) -> Result<String, LmStudioError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(DEFAULT_BASE_URL.to_owned());
    }
    let mut base = trimmed.trim_end_matches('/').to_owned();
    if base.len() >= 3 && base.as_bytes()[base.len() - 3..].eq_ignore_ascii_case(b"/v1") {
        base.truncate(base.len() - 3);
        base = base.trim_end_matches('/').to_owned();
    }
    let parsed = reqwest::Url::parse(&base).map_err(|_| LmStudioError::InvalidUrl(trimmed.to_owned()))?;
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.host_str().is_none()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err(LmStudioError::InvalidUrl(trimmed.to_owned()));
    }
    // Plain http only to this machine: the API key and the prompts
    // would otherwise cross the network unencrypted
    if parsed.scheme() == "http" && !is_loopback_url(&base) {
        return Err(LmStudioError::InvalidUrl(trimmed.to_owned()));
    }
    Ok(base)
}

/// Normalizes an optional API key (trims whitespace and strips an accidental
/// leading `Bearer ` prefix).
pub fn normalize_api_key(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 7 && trimmed.as_bytes()[..7].eq_ignore_ascii_case(b"bearer ") {
        trimmed[7..].trim().to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// True when `url` points to the local loopback interface (`127.0.0.1`,
/// `localhost`, `::1`, or any loopback IP).
pub fn is_loopback_url(url: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(url) else {
        return false;
    };
    let Some(host) = parsed.host_str() else {
        return false;
    };
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    let bare = host.strip_prefix('[').and_then(|s| s.strip_suffix(']')).unwrap_or(host);
    bare.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

fn build_client(base_url: &str, timeout: Duration) -> Result<reqwest::Client, LmStudioError> {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
    let origin = reqwest::Url::parse(base_url).map_err(|e| LmStudioError::Unreachable(e.to_string()))?;
    let mut builder = reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(timeout)
        // Refuse any redirect leaving the configured origin (scheme, host, port)
        // so loopback-only HTTP cannot redirect off-host and prompts cannot be
        // forwarded to another server.
        .redirect(reqwest::redirect::Policy::custom(move |attempt| {
            let same_origin = attempt.url().scheme() == origin.scheme()
                && attempt.url().host_str() == origin.host_str()
                && attempt.url().port_or_known_default() == origin.port_or_known_default();
            if !same_origin {
                attempt.error("refusing cross-origin redirect")
            } else if attempt.previous().len() > 5 {
                attempt.stop()
            } else {
                attempt.follow()
            }
        }));
    if is_loopback_url(base_url) {
        builder = builder.no_proxy();
    }
    builder.build().map_err(|e| LmStudioError::Unreachable(e.to_string()))
}

#[derive(Deserialize)]
struct ModelsResponse {
    #[serde(default)]
    data: Vec<ModelItem>,
}

#[derive(Deserialize)]
struct ModelItem {
    #[serde(default)]
    id: String,
}

#[derive(Serialize)]
struct OpenAiChatRequest<'a> {
    model: &'a str,
    messages: [OpenAiMessage<'a>; 2],
    temperature: f32,
    max_tokens: u32,
    stream: bool,
}

#[derive(Serialize)]
struct OpenAiMessage<'a> {
    role: &'a str,
    content: &'a str,
}

#[derive(Deserialize)]
struct OpenAiChatResponse {
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    choices: Vec<OpenAiChoice>,
}

#[derive(Deserialize)]
struct OpenAiChoice {
    #[serde(default)]
    message: OpenAiReplyMessage,
}

#[derive(Default, Deserialize)]
struct OpenAiReplyMessage {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    reasoning_content: Option<String>,
}

#[derive(Deserialize)]
struct OpenAiStreamResponse {
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    choices: Vec<OpenAiStreamChoice>,
}

#[derive(Deserialize)]
struct OpenAiStreamChoice {
    #[serde(default)]
    delta: OpenAiReplyMessage,
}

/// Event emitted while streaming a chat completion from LM Studio (`stream: true`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatStreamEvent {
    Delta { model: Option<String>, text: String },
    Done(ChatReply),
    Error(LmStudioError),
}

/// Cancellation handle for an in-flight streaming request; dropping it cancels the stream.
pub struct ChatStreamCancel {
    cancelled: Arc<AtomicBool>,
    abort: Option<tokio::task::AbortHandle>,
}

impl ChatStreamCancel {
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        if let Some(abort) = &self.abort {
            abort.abort();
        }
    }
}

impl Drop for ChatStreamCancel {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// Handle returned by [`chat_stream`] yielding incremental SSE events until completion.
pub struct ChatStream {
    cancel: ChatStreamCancel,
    rx: mpsc::UnboundedReceiver<ChatStreamEvent>,
}

impl ChatStream {
    /// Splits this stream into its drop-to-cancel guard and event receiver.
    pub fn into_parts(self) -> (ChatStreamCancel, mpsc::UnboundedReceiver<ChatStreamEvent>) {
        (self.cancel, self.rx)
    }
}

/// Constructs an immediate single-shot [`ChatStream`] (used by UI test mocks).
pub fn mock_stream(outcome: Result<ChatReply, LmStudioError>) -> ChatStream {
    let (tx, rx) = mpsc::unbounded_channel();
    match outcome {
        Ok(reply) => {
            let _ = tx.send(ChatStreamEvent::Done(reply));
        }
        Err(err) => {
            let _ = tx.send(ChatStreamEvent::Error(err));
        }
    }
    ChatStream { cancel: ChatStreamCancel { cancelled: Arc::new(AtomicBool::new(false)), abort: None }, rx }
}

/// Incremental `<think>...</think>` stripper for streamed token deltas.
#[derive(Default)]
struct ThinkStreamFilter {
    in_think: bool,
    pending: String,
    emitted_any: bool,
}

impl ThinkStreamFilter {
    fn trailing_partial_len(text: &str, tag: &str) -> usize {
        let max = text.len().min(tag.len().saturating_sub(1));
        for len in (1..=max).rev() {
            if let Some(tail) = text.get(text.len() - len..)
                && tag.starts_with(tail)
            {
                return len;
            }
        }
        0
    }

    fn push(&mut self, chunk: &str) -> String {
        self.pending.push_str(chunk);
        let mut out = String::new();
        loop {
            if !self.in_think {
                if let Some(at) = self.pending.find("<think>") {
                    out.push_str(&self.pending[..at]);
                    self.pending.drain(..at + "<think>".len());
                    self.in_think = true;
                    continue;
                }
                let keep = Self::trailing_partial_len(&self.pending, "<think>");
                let emit_end = self.pending.len() - keep;
                if emit_end > 0 {
                    out.push_str(&self.pending[..emit_end]);
                    self.pending.drain(..emit_end);
                }
                break;
            } else {
                if let Some(at) = self.pending.find("</think>") {
                    self.pending.drain(..at + "</think>".len());
                    self.in_think = false;
                    continue;
                }
                let keep = Self::trailing_partial_len(&self.pending, "</think>");
                let drop_end = self.pending.len() - keep;
                if drop_end > 0 {
                    self.pending.drain(..drop_end);
                }
                break;
            }
        }
        if !self.emitted_any && !out.is_empty() {
            let trimmed = out.trim_start();
            if trimmed.is_empty() {
                return String::new();
            }
            if trimmed.len() != out.len() {
                out = trimmed.to_owned();
            }
            self.emitted_any = true;
        }
        out
    }

    fn finish(&mut self) -> String {
        if self.in_think || self.pending.is_empty() {
            self.pending.clear();
            return String::new();
        }
        let mut tail = std::mem::take(&mut self.pending);
        if !self.emitted_any {
            tail = tail.trim_start().to_owned();
        }
        tail.trim_end().to_owned()
    }
}

enum SseLine {
    Delta { model: Option<String>, content: String, reasoning: String },
    Done,
}

fn parse_sse_data_line(line: &str) -> Result<Option<SseLine>, LmStudioError> {
    let trimmed = line.trim();
    let Some(payload) = trimmed.strip_prefix("data:") else {
        return Ok(None);
    };
    let payload = payload.trim();
    if payload.is_empty() {
        return Ok(None);
    }
    if payload == "[DONE]" {
        return Ok(Some(SseLine::Done));
    }
    let chunk: OpenAiStreamResponse =
        serde_json::from_str(payload).map_err(|e| LmStudioError::BadResponse(e.to_string()))?;
    let model = chunk.model.map(|m| m.trim().to_owned()).filter(|m| !m.is_empty());
    let mut content = String::new();
    let mut reasoning = String::new();
    if let Some(choice) = chunk.choices.into_iter().next() {
        if let Some(c) = choice.delta.content {
            content = c;
        }
        if let Some(r) = choice.delta.reasoning_content {
            reasoning = r;
        }
    }
    Ok(Some(SseLine::Delta { model, content, reasoning }))
}

#[derive(Deserialize)]
struct OpenAiErrorEnvelope {
    error: OpenAiErrorBody,
}

#[derive(Deserialize)]
struct OpenAiErrorBody {
    #[serde(default)]
    message: String,
}

/// Parses a `/v1/models` JSON payload into unique non-empty model ids.
pub fn parse_models_json(body: &str) -> Result<Vec<String>, LmStudioError> {
    let parsed: ModelsResponse = serde_json::from_str(body).map_err(|e| LmStudioError::BadResponse(e.to_string()))?;
    let mut models = Vec::new();
    for item in parsed.data {
        let id = item.id.trim();
        if !id.is_empty() && !models.iter().any(|existing: &String| existing == id) {
            models.push(id.to_owned());
        }
    }
    Ok(models)
}

/// Picks the best default chat model from a list of loaded model ids
/// (prefers non-embedding models when multiple models are loaded).
pub fn pick_default_model(models: &[String]) -> Option<String> {
    models.iter().find(|m| !m.to_ascii_lowercase().contains("embed")).or_else(|| models.first()).cloned()
}

/// Removes `<think>...</think>` reasoning blocks emitted by local thinking
/// models (e.g. DeepSeek-R1, Qwen3) while preserving the final answer.
pub fn strip_think_tags(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find("<think>") {
        out.push_str(&rest[..start]);
        let after_open = &rest[start + "<think>".len()..];
        if let Some(end) = after_open.find("</think>") {
            rest = &after_open[end + "</think>".len()..];
        } else {
            // Unclosed `<think>`: drop the tag marker itself, keep nothing in `out` yet
            rest = "";
            break;
        }
    }
    out.push_str(rest);
    let cleaned = out.trim();
    if !cleaned.is_empty() {
        return cleaned.to_owned();
    }
    // If the entire output was inside `<think>` (e.g. token budget hit mid-thought),
    // return the raw content with the literal tag wrappers removed.
    raw.replace("<think>", "").replace("</think>", "").trim().to_owned()
}

/// Parses a `/v1/chat/completions` JSON payload into a [`ChatReply`].
pub fn parse_chat_json(body: &str, requested_model: &str) -> Result<ChatReply, LmStudioError> {
    let parsed: OpenAiChatResponse =
        serde_json::from_str(body).map_err(|e| LmStudioError::BadResponse(e.to_string()))?;
    let choice = parsed.choices.into_iter().next().ok_or(LmStudioError::EmptyReply)?;
    let raw = choice
        .message
        .content
        .filter(|s| !s.trim().is_empty())
        .or_else(|| choice.message.reasoning_content.filter(|s| !s.trim().is_empty()))
        .ok_or(LmStudioError::EmptyReply)?;
    let content = strip_think_tags(&raw);
    if content.is_empty() {
        return Err(LmStudioError::EmptyReply);
    }
    let model = parsed
        .model
        .map(|m| m.trim().to_owned())
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| requested_model.to_owned());
    Ok(ChatReply { model, content })
}

fn extract_error_detail(status: u16, body: &str) -> LmStudioError {
    let detail = serde_json::from_str::<OpenAiErrorEnvelope>(body)
        .map(|e| e.error.message.trim().to_owned())
        .unwrap_or_else(|_| body.trim().chars().take(240).collect());
    let lower = detail.to_ascii_lowercase();
    if lower.contains("no models loaded") || lower.contains("no model loaded") {
        return LmStudioError::NoModelLoaded;
    }
    LmStudioError::HttpStatus { status, detail }
}

/// A response body is a models list or a chat reply: a few KiB in
/// practice. Cap it so a hostile or broken endpoint cannot exhaust
/// the UI host's memory with an endless body
const MAX_BODY_BYTES: usize = 2 << 20;

async fn read_capped(mut resp: reqwest::Response) -> Result<String, LmStudioError> {
    let mut buf = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| LmStudioError::BadResponse(e.to_string()))? {
        if buf.len() + chunk.len() > MAX_BODY_BYTES {
            return Err(LmStudioError::BadResponse("response larger than 2 MiB".into()));
        }
        buf.extend_from_slice(&chunk);
    }
    String::from_utf8(buf).map_err(|e| LmStudioError::BadResponse(e.to_string()))
}

async fn fetch_models_async(base: &str, api_key: &str) -> Result<Vec<String>, LmStudioError> {
    let client = build_client(base, MODELS_TIMEOUT)?;
    let url = format!("{base}/v1/models");
    let token = normalize_api_key(api_key);
    let mut req = client.get(&url);
    if !token.is_empty() {
        req = req.header(reqwest::header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let resp = req.send().await.map_err(|e| LmStudioError::Unreachable(e.to_string()))?;
    let status = resp.status();
    let body = read_capped(resp).await?;
    if !status.is_success() {
        return Err(extract_error_detail(status.as_u16(), &body));
    }
    parse_models_json(&body)
}

async fn chat_async(req: ChatRequest) -> Result<ChatReply, LmStudioError> {
    let base = normalize_base_url(&req.base_url)?;
    let model = {
        let trimmed = req.model.trim();
        if !trimmed.is_empty() {
            trimmed.to_owned()
        } else {
            let models = fetch_models_async(&base, &req.api_key).await?;
            pick_default_model(&models).ok_or(LmStudioError::NoModelLoaded)?
        }
    };

    let client = build_client(&base, CHAT_TIMEOUT)?;
    let url = format!("{base}/v1/chat/completions");
    let payload = OpenAiChatRequest {
        model: &model,
        messages: [
            OpenAiMessage { role: "system", content: &req.system },
            OpenAiMessage { role: "user", content: &req.user },
        ],
        temperature: req.temperature,
        max_tokens: req.max_tokens,
        stream: false,
    };
    let json = serde_json::to_string(&payload).map_err(|e| LmStudioError::BadResponse(e.to_string()))?;
    let token = normalize_api_key(&req.api_key);
    let mut http_req = client.post(&url).header(reqwest::header::CONTENT_TYPE, "application/json");
    if !token.is_empty() {
        http_req = http_req.header(reqwest::header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let resp = http_req.body(json).send().await.map_err(|e| LmStudioError::Unreachable(e.to_string()))?;
    let status = resp.status();
    let body = read_capped(resp).await?;
    if !status.is_success() {
        return Err(extract_error_detail(status.as_u16(), &body));
    }
    parse_chat_json(&body, &model)
}

async fn chat_stream_async(req: ChatRequest, tx: &mpsc::UnboundedSender<ChatStreamEvent>, cancelled: &AtomicBool) {
    let base = match normalize_base_url(&req.base_url) {
        Ok(b) => b,
        Err(e) => {
            let _ = tx.send(ChatStreamEvent::Error(e));
            return;
        }
    };
    let model = {
        let trimmed = req.model.trim();
        if !trimmed.is_empty() {
            trimmed.to_owned()
        } else {
            match fetch_models_async(&base, &req.api_key).await {
                Ok(models) => match pick_default_model(&models) {
                    Some(m) => m,
                    None => {
                        let _ = tx.send(ChatStreamEvent::Error(LmStudioError::NoModelLoaded));
                        return;
                    }
                },
                Err(e) => {
                    let _ = tx.send(ChatStreamEvent::Error(e));
                    return;
                }
            }
        }
    };
    if cancelled.load(Ordering::Acquire) {
        return;
    }

    let client = match build_client(&base, CHAT_TIMEOUT) {
        Ok(c) => c,
        Err(e) => {
            let _ = tx.send(ChatStreamEvent::Error(e));
            return;
        }
    };
    let url = format!("{base}/v1/chat/completions");
    let payload = OpenAiChatRequest {
        model: &model,
        messages: [
            OpenAiMessage { role: "system", content: &req.system },
            OpenAiMessage { role: "user", content: &req.user },
        ],
        temperature: req.temperature,
        max_tokens: req.max_tokens,
        stream: true,
    };
    let json = match serde_json::to_string(&payload) {
        Ok(j) => j,
        Err(e) => {
            let _ = tx.send(ChatStreamEvent::Error(LmStudioError::BadResponse(e.to_string())));
            return;
        }
    };
    let token = normalize_api_key(&req.api_key);
    let mut http_req = client.post(&url).header(reqwest::header::CONTENT_TYPE, "application/json");
    if !token.is_empty() {
        http_req = http_req.header(reqwest::header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let mut resp = match http_req.body(json).send().await {
        Ok(r) => r,
        Err(e) => {
            let _ = tx.send(ChatStreamEvent::Error(LmStudioError::Unreachable(e.to_string())));
            return;
        }
    };
    let status = resp.status();
    if !status.is_success() {
        let err = match read_capped(resp).await {
            Ok(body) => extract_error_detail(status.as_u16(), &body),
            Err(e) => e,
        };
        let _ = tx.send(ChatStreamEvent::Error(err));
        return;
    }
    // Fall back cleanly if an OpenAI-compatible server ignores `stream: true` and returns JSON.
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if content_type.contains("application/json") {
        let outcome = match read_capped(resp).await {
            Ok(body) => parse_chat_json(&body, &model),
            Err(e) => Err(e),
        };
        match outcome {
            Ok(reply) => {
                let _ = tx.send(ChatStreamEvent::Done(reply));
            }
            Err(e) => {
                let _ = tx.send(ChatStreamEvent::Error(e));
            }
        }
        return;
    }

    let mut raw_buf: Vec<u8> = Vec::new();
    let mut total_bytes = 0usize;
    let mut resolved_model = model;
    let mut filter = ThinkStreamFilter::default();
    let mut visible_acc = String::new();
    let mut raw_acc = String::new();
    let mut saw_done = false;

    loop {
        if cancelled.load(Ordering::Acquire) {
            return;
        }
        let chunk = match resp.chunk().await {
            Ok(Some(c)) => c,
            Ok(None) => break,
            Err(e) => {
                let _ = tx.send(ChatStreamEvent::Error(LmStudioError::BadResponse(e.to_string())));
                return;
            }
        };
        total_bytes = total_bytes.saturating_add(chunk.len());
        if total_bytes > MAX_BODY_BYTES {
            let _ = tx.send(ChatStreamEvent::Error(LmStudioError::BadResponse("response larger than 2 MiB".into())));
            return;
        }
        raw_buf.extend_from_slice(&chunk);
        while let Some(nl) = raw_buf.iter().position(|&b| b == b'\n') {
            let mut line_bytes: Vec<u8> = raw_buf.drain(..=nl).collect();
            while matches!(line_bytes.last(), Some(b'\n' | b'\r')) {
                line_bytes.pop();
            }
            let line = String::from_utf8_lossy(&line_bytes);
            match parse_sse_data_line(&line) {
                Ok(Some(SseLine::Done)) => {
                    saw_done = true;
                    break;
                }
                Ok(Some(SseLine::Delta { model: m, content, reasoning })) => {
                    if let Some(m) = m {
                        resolved_model = m;
                    }
                    if !content.is_empty() {
                        raw_acc.push_str(&content);
                        let delta = filter.push(&content);
                        if !delta.is_empty() {
                            visible_acc.push_str(&delta);
                            let _ =
                                tx.send(ChatStreamEvent::Delta { model: Some(resolved_model.clone()), text: delta });
                        }
                    } else if !reasoning.is_empty() {
                        raw_acc.push_str(&reasoning);
                    }
                }
                Ok(None) => {}
                Err(e) => {
                    let _ = tx.send(ChatStreamEvent::Error(e));
                    return;
                }
            }
        }
        if saw_done {
            break;
        }
    }

    if !raw_buf.is_empty() {
        let line = String::from_utf8_lossy(&raw_buf);
        if let Ok(Some(SseLine::Delta { model: m, content, reasoning })) = parse_sse_data_line(&line) {
            if let Some(m) = m {
                resolved_model = m;
            }
            if !content.is_empty() {
                raw_acc.push_str(&content);
                let delta = filter.push(&content);
                if !delta.is_empty() {
                    visible_acc.push_str(&delta);
                }
            } else if !reasoning.is_empty() {
                raw_acc.push_str(&reasoning);
            }
        }
    }

    let tail = filter.finish();
    if !tail.is_empty() {
        visible_acc.push_str(&tail);
    }
    let content =
        if !visible_acc.trim().is_empty() { visible_acc.trim().to_owned() } else { strip_think_tags(&raw_acc) };
    if content.is_empty() {
        let _ = tx.send(ChatStreamEvent::Error(LmStudioError::EmptyReply));
        return;
    }
    let _ = tx.send(ChatStreamEvent::Done(ChatReply { model: resolved_model, content }));
}

/// Fetches the list of models loaded in an OpenAI-compatible server (`GET /v1/models`).
pub fn list_models(base_url: String, api_key: String) -> oneshot::Receiver<Result<Vec<String>, LmStudioError>> {
    let (tx, rx) = oneshot::channel();
    crate::connection::runtime_handle().spawn(async move {
        let result = match normalize_base_url(&base_url) {
            Ok(base) => fetch_models_async(&base, &api_key).await,
            Err(e) => Err(e),
        };
        let _ = tx.send(result);
    });
    rx
}

/// Sends a single chat completion request to LM Studio (`POST /v1/chat/completions`).
pub fn chat(req: ChatRequest) -> oneshot::Receiver<Result<ChatReply, LmStudioError>> {
    let (tx, rx) = oneshot::channel();
    crate::connection::runtime_handle().spawn(async move {
        let result = chat_async(req).await;
        let _ = tx.send(result);
    });
    rx
}

/// Sends a streaming chat completion request (`stream: true`) to LM Studio.
pub fn chat_stream(req: ChatRequest) -> ChatStream {
    let (tx, rx) = mpsc::unbounded_channel();
    let cancelled = Arc::new(AtomicBool::new(false));
    let cancel_flag = Arc::clone(&cancelled);
    let join = crate::connection::runtime_handle().spawn(async move {
        chat_stream_async(req, &tx, &cancel_flag).await;
    });
    ChatStream { cancel: ChatStreamCancel { cancelled, abort: Some(join.abort_handle()) }, rx }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_url_handles_empty_trailing_slashes_and_v1() {
        assert_eq!(normalize_base_url("").unwrap(), DEFAULT_BASE_URL);
        assert_eq!(normalize_base_url("   ").unwrap(), DEFAULT_BASE_URL);
        assert_eq!(normalize_base_url("http://127.0.0.1:1234/").unwrap(), "http://127.0.0.1:1234");
        assert_eq!(normalize_base_url("http://localhost:1234/v1").unwrap(), "http://localhost:1234");
        assert_eq!(normalize_base_url("http://localhost:1234/V1/").unwrap(), "http://localhost:1234");
        assert_eq!(normalize_base_url("https://lm.local:8443/api").unwrap(), "https://lm.local:8443/api");
        assert!(matches!(normalize_base_url("ftp://127.0.0.1:1234"), Err(LmStudioError::InvalidUrl(_))));
        assert!(matches!(normalize_base_url("not a url"), Err(LmStudioError::InvalidUrl(_))));
        // Plain http only to loopback: the bearer key must not cross
        // the network in clear text
        assert!(matches!(normalize_base_url("http://192.168.1.50:1234"), Err(LmStudioError::InvalidUrl(_))));
        assert!(matches!(normalize_base_url("http://example.com:1234"), Err(LmStudioError::InvalidUrl(_))));
        assert_eq!(normalize_base_url("https://192.168.1.50:8443").unwrap(), "https://192.168.1.50:8443");
    }

    #[test]
    fn loopback_detection_matches_local_hosts_only() {
        assert!(is_loopback_url("http://127.0.0.1:1234"));
        assert!(is_loopback_url("http://localhost:1234"));
        assert!(is_loopback_url("http://LOCALHOST:1234"));
        assert!(is_loopback_url("http://[::1]:1234"));
        assert!(!is_loopback_url("http://192.168.1.50:1234"));
        assert!(!is_loopback_url("https://example.com"));
    }

    #[test]
    fn parse_models_and_pick_non_embedding_default() {
        let json = r#"{"data":[{"id":"text-embedding-nomic-embed-text-v1.5"},{"id":"qwen2.5-7b-instruct"},{"id":"qwen2.5-7b-instruct"},{"id":""}]}"#;
        let models = parse_models_json(json).unwrap();
        assert_eq!(models, vec!["text-embedding-nomic-embed-text-v1.5", "qwen2.5-7b-instruct"]);
        assert_eq!(pick_default_model(&models).as_deref(), Some("qwen2.5-7b-instruct"));
        assert_eq!(pick_default_model(&["only-embed".into()]).as_deref(), Some("only-embed"));
        assert_eq!(pick_default_model(&[]), None);
    }

    #[test]
    fn strip_think_tags_preserves_answer_and_handles_fallback() {
        assert_eq!(strip_think_tags("<think>step 1\nstep 2</think>\n\nFinal answer."), "Final answer.");
        assert_eq!(strip_think_tags("Plain reply"), "Plain reply");
        assert_eq!(strip_think_tags("<think>only thought"), "only thought");
    }

    #[test]
    fn parse_chat_response_handles_content_and_errors() {
        let ok = r#"{"model":"qwen3-8b","choices":[{"message":{"content":"<think>check</think>Use AFH channel 6"}}]}"#;
        let reply = parse_chat_json(ok, "auto").unwrap();
        assert_eq!(reply.model, "qwen3-8b");
        assert_eq!(reply.content, "Use AFH channel 6");

        let empty = r#"{"choices":[{"message":{"content":"   "}}]}"#;
        assert_eq!(parse_chat_json(empty, "m"), Err(LmStudioError::EmptyReply));

        let err = extract_error_detail(404, r#"{"error":{"message":"No models loaded. Please load a model."}}"#);
        assert_eq!(err, LmStudioError::NoModelLoaded);
    }

    #[test]
    fn normalize_api_key_strips_bearer_and_ollama_urls_work() {
        assert_eq!(normalize_api_key("  Bearer sk-test  "), "sk-test");
        assert_eq!(normalize_api_key("sk-plain"), "sk-plain");
        assert_eq!(normalize_api_key("   "), "");
        assert_eq!(normalize_base_url("http://127.0.0.1:11434/v1").unwrap(), OLLAMA_BASE_URL);
        assert_eq!(normalize_base_url("http://127.0.0.1:8080/v1/").unwrap(), LLAMA_CPP_BASE_URL);
        // Non-ASCII UTF-8 inputs must not panic on byte-boundary checks, and query/fragment/userinfo are rejected.
        assert_eq!(normalize_api_key("àààà"), "àààà");
        assert!(normalize_base_url("http://127.0.0.1/éé").is_ok());
        assert!(normalize_base_url("https://example.com?a=1").is_err());
        assert!(normalize_base_url("https://example.com#frag").is_err());
        assert!(normalize_base_url("https://user:pass@example.com").is_err());
    }

    #[test]
    fn think_stream_filter_handles_split_tags_across_chunks() {
        let mut f = ThinkStreamFilter::default();
        let mut vis = String::new();
        for chunk in ["<thi", "nk>hidden ", "step</thi", "nk>\n\nHello ", "world<t", "hink>more"] {
            vis.push_str(&f.push(chunk));
        }
        vis.push_str(&f.finish());
        assert_eq!(vis, "Hello world");
    }

    #[test]
    fn parse_sse_data_line_extracts_delta_and_done() {
        assert!(parse_sse_data_line("event: ping").unwrap().is_none());
        assert!(matches!(parse_sse_data_line("data: [DONE]").unwrap(), Some(SseLine::Done)));
        let parsed =
            parse_sse_data_line(r#"data: {"model":"qwen3","choices":[{"delta":{"content":"สวัสดี"}}]}"#).unwrap();
        match parsed {
            Some(SseLine::Delta { model, content, .. }) => {
                assert_eq!(model.as_deref(), Some("qwen3"));
                assert_eq!(content, "สวัสดี");
            }
            _ => panic!("expected SSE delta"),
        }
    }
}
