use anyhow::{Context, Result, bail};
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::env;
use std::time::Duration;

const DEFAULT_OPENAI_MODEL: &str = "gpt-4.1-mini";
const DEFAULT_ANTHROPIC_MODEL: &str = "claude-3-5-sonnet-latest";
const DEFAULT_DEEPSEEK_MODEL: &str = "deepseek-v4-flash";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AiProvider {
    OpenAi,
    Anthropic,
    DeepSeek,
}

#[derive(Debug, Clone)]
pub struct AiConfig {
    pub provider: AiProvider,
    pub model: String,
    pub api_key: String,
    pub base_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiImage {
    pub media_type: String,
    pub data_base64: String,
}

impl AiImage {
    pub fn from_bytes(media_type: impl Into<String>, bytes: &[u8]) -> Self {
        Self {
            media_type: media_type.into(),
            data_base64: base64_encode(bytes),
        }
    }

    pub fn from_base64(media_type: impl Into<String>, data_base64: impl Into<String>) -> Self {
        Self {
            media_type: media_type.into(),
            data_base64: data_base64.into(),
        }
    }

    fn data_url(&self) -> String {
        format!("data:{};base64,{}", self.media_type, self.data_base64)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiMessage {
    pub role: AiRole,
    pub content: String,
    #[serde(default)]
    pub images: Vec<AiImage>,
}

impl AiMessage {
    pub fn text(role: AiRole, content: impl Into<String>) -> Self {
        Self {
            role,
            content: content.into(),
            images: Vec::new(),
        }
    }

    pub fn with_images(role: AiRole, content: impl Into<String>, images: Vec<AiImage>) -> Self {
        Self {
            role,
            content: content.into(),
            images,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AiRole {
    System,
    User,
    Assistant,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiRequest {
    pub messages: Vec<AiMessage>,
    #[serde(default)]
    pub temperature: Option<f64>,
    #[serde(default)]
    pub max_tokens: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiResponse {
    pub provider: AiProvider,
    pub model: String,
    pub text: String,
    pub raw: Value,
}

pub fn complete(config: AiConfig, request: AiRequest) -> Result<AiResponse> {
    match config.provider {
        AiProvider::OpenAi => complete_openai(config, request),
        AiProvider::Anthropic => complete_anthropic(config, request),
        AiProvider::DeepSeek => complete_deepseek(config, request),
    }
}

pub fn default_model(provider: AiProvider) -> &'static str {
    match provider {
        AiProvider::OpenAi => DEFAULT_OPENAI_MODEL,
        AiProvider::Anthropic => DEFAULT_ANTHROPIC_MODEL,
        AiProvider::DeepSeek => DEFAULT_DEEPSEEK_MODEL,
    }
}

pub fn default_base_url(provider: AiProvider) -> &'static str {
    match provider {
        AiProvider::OpenAi => "https://api.openai.com/v1",
        AiProvider::Anthropic => "https://api.anthropic.com/v1",
        AiProvider::DeepSeek => "https://api.deepseek.com",
    }
}

pub fn config_from_env(provider: AiProvider, model: Option<String>) -> Result<AiConfig> {
    let (key_env, base_env, default_base, default_model_name) = match provider {
        AiProvider::OpenAi => (
            "OPENAI_API_KEY",
            "OPENAI_BASE_URL",
            default_base_url(AiProvider::OpenAi),
            DEFAULT_OPENAI_MODEL,
        ),
        AiProvider::Anthropic => (
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_BASE_URL",
            default_base_url(AiProvider::Anthropic),
            DEFAULT_ANTHROPIC_MODEL,
        ),
        AiProvider::DeepSeek => (
            "DEEPSEEK_API_KEY",
            "DEEPSEEK_BASE_URL",
            default_base_url(AiProvider::DeepSeek),
            DEFAULT_DEEPSEEK_MODEL,
        ),
    };
    let api_key = env::var(key_env).with_context(|| format!("{key_env} is not set"))?;
    let mut base_url = env::var(base_env).unwrap_or_else(|_| default_base.to_string());
    if provider == AiProvider::DeepSeek {
        base_url = normalize_deepseek_openai_base_url(&base_url);
    }
    let env_model = match provider {
        AiProvider::OpenAi => "OPENAI_MODEL",
        AiProvider::Anthropic => "ANTHROPIC_MODEL",
        AiProvider::DeepSeek => "DEEPSEEK_MODEL",
    };
    let model = model
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            env::var(env_model)
                .ok()
                .filter(|value| !value.trim().is_empty())
        })
        .unwrap_or_else(|| default_model_name.to_string());
    Ok(AiConfig {
        provider,
        model,
        api_key,
        base_url,
    })
}

/// Build the provider-specific JSON body without sending it.
///
/// Kept separate from [`complete`] so the exact vision payload can be dumped,
/// inspected, and unit-tested without an API key or network access.
pub fn build_request_body(provider: AiProvider, model: &str, request: &AiRequest) -> Result<Value> {
    match provider {
        AiProvider::OpenAi => openai_body(model, request),
        AiProvider::Anthropic => anthropic_body(model, request),
        AiProvider::DeepSeek => deepseek_body(model, request),
    }
}

fn deepseek_body(model: &str, request: &AiRequest) -> Result<Value> {
    let messages = request
        .messages
        .iter()
        .map(|message| {
            json!({
                "role": openai_role(message.role),
                "content": chat_content(message),
            })
        })
        .collect::<Vec<_>>();
    let mut body = json!({
        "model": model,
        "messages": messages,
    });
    if let Some(temperature) = request.temperature {
        body["temperature"] = json!(temperature);
    }
    if let Some(max_tokens) = request.max_tokens {
        body["max_tokens"] = json!(max_tokens);
    }
    Ok(body)
}

fn openai_body(model: &str, request: &AiRequest) -> Result<Value> {
    let input = request
        .messages
        .iter()
        .map(|message| {
            json!({
                "role": openai_role(message.role),
                "content": openai_content(message),
            })
        })
        .collect::<Vec<_>>();
    let mut body = json!({
        "model": model,
        "input": input,
    });
    if let Some(temperature) = request.temperature {
        body["temperature"] = json!(temperature);
    }
    if let Some(max_tokens) = request.max_tokens {
        body["max_output_tokens"] = json!(max_tokens);
    }
    Ok(body)
}

fn anthropic_body(model: &str, request: &AiRequest) -> Result<Value> {
    let mut system = Vec::new();
    let mut messages = Vec::new();
    for message in &request.messages {
        match message.role {
            AiRole::System => {
                if !message.images.is_empty() {
                    bail!("Anthropic system messages cannot carry images");
                }
                system.push(message.content.clone());
            }
            AiRole::User | AiRole::Assistant => {
                let content = if message.images.is_empty() {
                    json!(message.content)
                } else {
                    let mut parts = Vec::new();
                    for image in &message.images {
                        parts.push(json!({
                            "type": "image",
                            "source": {
                                "type": "base64",
                                "media_type": image.media_type,
                                "data": image.data_base64,
                            },
                        }));
                    }
                    parts.push(json!({ "type": "text", "text": message.content }));
                    json!(parts)
                };
                messages.push(json!({
                    "role": anthropic_role(message.role),
                    "content": content,
                }));
            }
        }
    }
    if messages.is_empty() {
        bail!("Anthropic request requires at least one user or assistant message");
    }
    let mut body = json!({
        "model": model,
        "max_tokens": request.max_tokens.unwrap_or(512),
        "messages": messages,
    });
    if !system.is_empty() {
        body["system"] = json!(system.join("\n\n"));
    }
    if let Some(temperature) = request.temperature {
        body["temperature"] = json!(temperature);
    }
    Ok(body)
}

/// OpenAI chat-completion style content parts, used by DeepSeek.
fn chat_content(message: &AiMessage) -> Value {
    if message.images.is_empty() {
        return json!(message.content);
    }
    let mut parts = vec![json!({ "type": "text", "text": message.content })];
    for image in &message.images {
        parts.push(json!({
            "type": "image_url",
            "image_url": { "url": image.data_url() },
        }));
    }
    json!(parts)
}

/// OpenAI Responses API content parts.
fn openai_content(message: &AiMessage) -> Value {
    if message.images.is_empty() {
        return json!(message.content);
    }
    let mut parts = vec![json!({ "type": "input_text", "text": message.content })];
    for image in &message.images {
        parts.push(json!({
            "type": "input_image",
            "image_url": image.data_url(),
        }));
    }
    json!(parts)
}

fn complete_deepseek(config: AiConfig, request: AiRequest) -> Result<AiResponse> {
    let body = deepseek_body(&config.model, &request)?;
    let raw = http_client()
        .post(format!("{}/chat/completions", trim_slash(&config.base_url)))
        .bearer_auth(&config.api_key)
        .json(&body)
        .send()
        .context("DeepSeek request failed")?
        .error_for_status()
        .context("DeepSeek returned an error status")?
        .json::<Value>()
        .context("DeepSeek response was not JSON")?;
    let text = extract_chat_completion_text(&raw)
        .context("DeepSeek response did not contain message content")?;

    Ok(AiResponse {
        provider: AiProvider::DeepSeek,
        model: config.model,
        text,
        raw,
    })
}

fn complete_openai(config: AiConfig, request: AiRequest) -> Result<AiResponse> {
    let body = openai_body(&config.model, &request)?;
    let raw = http_client()
        .post(format!("{}/responses", trim_slash(&config.base_url)))
        .bearer_auth(&config.api_key)
        .json(&body)
        .send()
        .context("OpenAI request failed")?
        .error_for_status()
        .context("OpenAI returned an error status")?
        .json::<Value>()
        .context("OpenAI response was not JSON")?;
    let text = raw
        .get("output_text")
        .and_then(Value::as_str)
        .map(ToString::to_string)
        .or_else(|| extract_openai_output_text(&raw))
        .context("OpenAI response did not contain output text")?;

    Ok(AiResponse {
        provider: AiProvider::OpenAi,
        model: config.model,
        text,
        raw,
    })
}

fn complete_anthropic(config: AiConfig, request: AiRequest) -> Result<AiResponse> {
    let body = anthropic_body(&config.model, &request)?;
    let raw = http_client()
        .post(format!("{}/messages", trim_slash(&config.base_url)))
        .header("x-api-key", &config.api_key)
        .header("anthropic-version", "2023-06-01")
        .json(&body)
        .send()
        .context("Anthropic request failed")?
        .error_for_status()
        .context("Anthropic returned an error status")?
        .json::<Value>()
        .context("Anthropic response was not JSON")?;
    let text = raw
        .get("content")
        .and_then(Value::as_array)
        .map(|content| {
            content
                .iter()
                .filter_map(|part| part.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("")
        })
        .filter(|text| !text.is_empty())
        .context("Anthropic response did not contain text content")?;

    Ok(AiResponse {
        provider: AiProvider::Anthropic,
        model: config.model,
        text,
        raw,
    })
}

fn http_client() -> Client {
    Client::builder()
        .timeout(Duration::from_secs(120))
        .build()
        .expect("valid reqwest client")
}

fn trim_slash(value: &str) -> &str {
    value.trim_end_matches('/')
}

fn normalize_deepseek_openai_base_url(value: &str) -> String {
    let mut base = trim_slash(value).to_string();
    for suffix in [
        "/anthropic/v1/messages",
        "/anthropic/v1",
        "/anthropic/messages",
        "/anthropic",
        "/chat/completions",
    ] {
        if let Some(stripped) = base.strip_suffix(suffix) {
            base = stripped.to_string();
            break;
        }
    }
    base
}

fn openai_role(role: AiRole) -> &'static str {
    match role {
        AiRole::System => "system",
        AiRole::User => "user",
        AiRole::Assistant => "assistant",
    }
}

fn anthropic_role(role: AiRole) -> &'static str {
    match role {
        AiRole::User | AiRole::System => "user",
        AiRole::Assistant => "assistant",
    }
}

fn extract_openai_output_text(raw: &Value) -> Option<String> {
    let output = raw.get("output")?.as_array()?;
    let mut chunks = Vec::new();
    for item in output {
        let Some(content) = item.get("content").and_then(Value::as_array) else {
            continue;
        };
        for part in content {
            if let Some(text) = part.get("text").and_then(Value::as_str) {
                chunks.push(text);
            }
        }
    }
    if chunks.is_empty() {
        None
    } else {
        Some(chunks.join(""))
    }
}

fn extract_chat_completion_text(raw: &Value) -> Option<String> {
    raw.get("choices")?
        .as_array()?
        .first()?
        .get("message")?
        .get("content")?
        .as_str()
        .map(ToString::to_string)
}

/// Standard base64 with padding; kept in-crate so the engine has no extra
/// dependency just for image payloads.
pub fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[(n >> 18) as usize & 0x3f] as char);
        out.push(TABLE[(n >> 12) as usize & 0x3f] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(n >> 6) as usize & 0x3f] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[n as usize & 0x3f] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image_message() -> AiMessage {
        AiMessage::with_images(
            AiRole::User,
            "look at the page",
            vec![AiImage::from_bytes("image/jpeg", b"fake-jpeg")],
        )
    }

    #[test]
    fn trim_slash_removes_trailing_slashes() {
        assert_eq!(
            trim_slash("https://example.com/v1/"),
            "https://example.com/v1"
        );
        assert_eq!(
            trim_slash("https://example.com/v1"),
            "https://example.com/v1"
        );
    }

    #[test]
    fn normalizes_deepseek_anthropic_base_to_openai_base() {
        assert_eq!(
            normalize_deepseek_openai_base_url("https://api.deepseek.com/anthropic"),
            "https://api.deepseek.com"
        );
        assert_eq!(
            normalize_deepseek_openai_base_url("https://api.deepseek.com/anthropic/v1/messages/"),
            "https://api.deepseek.com"
        );
        assert_eq!(
            normalize_deepseek_openai_base_url("https://api.deepseek.com"),
            "https://api.deepseek.com"
        );
    }

    #[test]
    fn encodes_base64_with_padding() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foob"), "Zm9vYg==");
        assert_eq!(base64_encode(b"fooba"), "Zm9vYmE=");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn deepseek_body_embeds_images_as_data_urls() {
        let request = AiRequest {
            messages: vec![AiMessage::text(AiRole::System, "system"), image_message()],
            temperature: Some(0.2),
            max_tokens: Some(64),
        };
        let body = build_request_body(AiProvider::DeepSeek, "deepseek-v4.1-flash", &request)
            .expect("body");
        assert_eq!(body["model"], "deepseek-v4.1-flash");
        assert_eq!(body["messages"][1]["content"][0]["type"], "text");
        assert_eq!(body["messages"][1]["content"][1]["type"], "image_url");
        assert_eq!(
            body["messages"][1]["content"][1]["image_url"]["url"],
            "data:image/jpeg;base64,ZmFrZS1qcGVn"
        );
        assert_eq!(body["temperature"], 0.2);
    }

    #[test]
    fn chat_body_keeps_multiple_images_in_order() {
        let message = AiMessage::with_images(
            AiRole::User,
            "reference then render",
            vec![
                AiImage::from_bytes("image/jpeg", b"reference"),
                AiImage::from_bytes("image/jpeg", b"render"),
            ],
        );
        let request = AiRequest {
            messages: vec![message],
            temperature: None,
            max_tokens: None,
        };
        let body = build_request_body(AiProvider::DeepSeek, "model", &request).expect("body");
        let parts = body["messages"][0]["content"].as_array().expect("parts");
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[0]["type"], "text");
        assert!(
            parts[1]["image_url"]["url"]
                .as_str()
                .expect("url")
                .ends_with("cmVmZXJlbmNl")
        );
        assert!(
            parts[2]["image_url"]["url"]
                .as_str()
                .expect("url")
                .ends_with("cmVuZGVy")
        );
    }

    #[test]
    fn openai_body_uses_input_image_parts() {
        let request = AiRequest {
            messages: vec![image_message()],
            temperature: None,
            max_tokens: Some(32),
        };
        let body = build_request_body(AiProvider::OpenAi, "gpt-4.1-mini", &request).expect("body");
        assert_eq!(body["input"][0]["content"][0]["type"], "input_text");
        assert_eq!(body["input"][0]["content"][1]["type"], "input_image");
        assert!(
            body["input"][0]["content"][1]["image_url"]
                .as_str()
                .unwrap()
                .starts_with("data:image/jpeg;base64,")
        );
        assert_eq!(body["max_output_tokens"], 32);
    }

    #[test]
    fn anthropic_body_uses_base64_image_sources() {
        let request = AiRequest {
            messages: vec![image_message()],
            temperature: None,
            max_tokens: Some(32),
        };
        let body = build_request_body(AiProvider::Anthropic, "claude-3-5-sonnet-latest", &request)
            .expect("body");
        let parts = body["messages"][0]["content"].as_array().expect("parts");
        assert_eq!(parts[0]["type"], "image");
        assert_eq!(parts[0]["source"]["type"], "base64");
        assert_eq!(parts[0]["source"]["media_type"], "image/jpeg");
        assert_eq!(parts[0]["source"]["data"], "ZmFrZS1qcGVn");
        assert_eq!(parts[1]["type"], "text");
    }

    #[test]
    fn text_only_messages_keep_the_legacy_string_content() {
        let request = AiRequest {
            messages: vec![AiMessage::text(AiRole::User, "hello")],
            temperature: None,
            max_tokens: None,
        };
        for (provider, key) in [
            (AiProvider::OpenAi, "input"),
            (AiProvider::DeepSeek, "messages"),
        ] {
            let body = build_request_body(provider, "model", &request).expect("body");
            assert!(body[key][0]["content"].is_string());
        }
        let body = build_request_body(AiProvider::Anthropic, "model", &request).expect("body");
        assert!(body["messages"][0]["content"].is_string());
    }

    #[test]
    fn anthropic_rejects_images_on_system_messages() {
        let request = AiRequest {
            messages: vec![AiMessage::with_images(
                AiRole::System,
                "system",
                vec![AiImage::from_bytes("image/jpeg", b"x")],
            )],
            temperature: None,
            max_tokens: None,
        };
        assert!(build_request_body(AiProvider::Anthropic, "model", &request).is_err());
    }

    #[test]
    fn extracts_nested_openai_output_text() {
        let raw = json!({
            "output": [{
                "content": [{
                    "type": "output_text",
                    "text": "ok"
                }]
            }]
        });
        assert_eq!(extract_openai_output_text(&raw), Some("ok".to_string()));
    }

    #[test]
    fn extracts_chat_completion_text() {
        let raw = json!({
            "choices": [{
                "message": {
                    "role": "assistant",
                    "content": "online"
                }
            }]
        });
        assert_eq!(
            extract_chat_completion_text(&raw),
            Some("online".to_string())
        );
    }
}
