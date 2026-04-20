use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::http;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Message {
    pub role: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<ToolCall>>,
}

impl Message {
    pub fn system(content: impl Into<String>) -> Self {
        Self::plain("system", content)
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self::plain("user", content)
    }

    pub fn assistant(content: Option<String>, tool_calls: Option<Vec<ToolCall>>) -> Self {
        Self {
            role: "assistant".into(),
            content,
            tool_call_id: None,
            tool_calls,
        }
    }

    pub fn tool(id: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            role: "tool".into(),
            content: Some(content.into()),
            tool_call_id: Some(id.into()),
            tool_calls: None,
        }
    }

    fn plain(role: &str, content: impl Into<String>) -> Self {
        Self {
            role: role.into(),
            content: Some(content.into()),
            tool_call_id: None,
            tool_calls: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolCall {
    #[serde(default = "default_tool_call_id")]
    pub id: String,
    #[serde(rename = "type", default = "default_tool_call_kind")]
    pub kind: String,
    pub function: FunctionCall,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FunctionCall {
    pub name: String,
    #[serde(deserialize_with = "string_or_json")]
    pub arguments: String,
}

#[derive(Debug, Clone)]
pub struct ChatClient {
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    pub http_proxy: Option<String>,
    pub no_proxy: Vec<String>,
}

impl ChatClient {
    pub fn complete(&self, messages: &[Message], tools: Vec<Value>) -> Result<Message, String> {
        let url = format!("{}/chat/completions", self.base_url.trim_end_matches('/'));
        let body = json!({
            "model": self.model,
            "messages": messages,
            "tools": tools,
            "tool_choice": "auto",
            "temperature": 0.2,
        });
        let response = http::post_json_with_proxy(
            &url,
            &self.api_key,
            &body.to_string(),
            600,
            self.proxy_for_url(&url),
        )?;
        parse_chat_response(&response)
    }

    fn proxy_for_url(&self, url: &str) -> Option<&str> {
        let proxy = self.http_proxy.as_deref()?;
        let host = http::host_from_url(url)?;
        let bypass = self.no_proxy.iter().any(|pattern| {
            let pattern = pattern.trim();
            pattern == "*"
                || pattern.eq_ignore_ascii_case(&host)
                || pattern
                    .strip_prefix('.')
                    .is_some_and(|suffix| host.ends_with(suffix))
        });
        (!bypass).then_some(proxy)
    }
}

pub fn parse_chat_response(response: &str) -> Result<Message, String> {
    let value: Value = serde_json::from_str(response)
        .map_err(|e| format!("failed to parse chat response JSON: {e}: {response}"))?;
    if let Some(error) = value.get("error") {
        return Err(format!("model returned error: {error}"));
    }
    let msg = value
        .get("choices")
        .and_then(|v| v.as_array())
        .and_then(|choices| choices.first())
        .and_then(|choice| choice.get("message"))
        .ok_or_else(|| format!("missing choices[0].message in response: {value}"))?;
    serde_json::from_value::<Message>(msg.clone())
        .map_err(|e| format!("failed to decode assistant message: {e}: {msg}"))
}

fn default_tool_call_id() -> String {
    "call_shadow".into()
}

fn default_tool_call_kind() -> String {
    "function".into()
}

fn string_or_json<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Value::deserialize(deserializer)?;
    match value {
        Value::String(s) => Ok(s),
        other => serde_json::to_string(&other).map_err(serde::de::Error::custom),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tool_call_response() {
        let raw = r#"{"choices":[{"message":{"role":"assistant","content":null,"tool_calls":[{"id":"call_1","type":"function","function":{"name":"read_file","arguments":"{\"file_path\":\"README.md\"}"}}]}}]}"#;
        let msg = parse_chat_response(raw).unwrap();
        assert_eq!(msg.tool_calls.unwrap()[0].function.name, "read_file");
    }

    #[test]
    fn parses_object_tool_arguments_from_local_models() {
        let raw = r#"{"choices":[{"message":{"role":"assistant","content":null,"tool_calls":[{"type":"function","function":{"name":"read_file","arguments":{"file_path":"README.md"}}}]}}]}"#;
        let msg = parse_chat_response(raw).unwrap();
        let call = &msg.tool_calls.unwrap()[0];
        assert_eq!(call.id, "call_shadow");
        assert_eq!(call.function.arguments, r#"{"file_path":"README.md"}"#);
    }
}
