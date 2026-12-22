//! Message types of the Claude CLI's stream-json protocol. No I/O. See PROTOCOL.md.
//!
//! Only fields the app acts on are typed. Everything else stays available as raw JSON, and a
//! message this version does not know becomes [`Incoming::Unknown`] instead of an error.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// Longest accepted line. A longer one means the stream is damaged.
pub const MAX_LINE_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub enum Incoming {
    ControlResponse {
        id: String,
        result: Result<Value, String>,
    },
    ControlRequest {
        id: String,
        request: HostRequest,
    },
    ControlCancel {
        id: String,
    },
    Stream(StreamKind, Value),
    /// Valid JSON of a type this version does not know.
    Unknown(Value),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamKind {
    System(String),
    Partial,
    Assistant,
    User,
    Result,
}

/// Something the CLI asks the host to do. Every variant needs an answer.
#[derive(Debug, Clone, PartialEq)]
pub enum HostRequest {
    CanUseTool(Box<ToolApproval>),
    Mcp { server: String, message: Value },
    Other { subtype: String, raw: Value },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolApproval {
    pub tool_name: String,
    #[serde(default)]
    pub input: Value,
    /// Rules the CLI offers for "always allow". Returned unchanged when the user picks one.
    #[serde(default)]
    pub permission_suggestions: Vec<Value>,
    #[serde(default)]
    pub blocked_path: Option<String>,
    #[serde(default)]
    pub decision_reason: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, thiserror::Error)]
pub enum ParseError {
    #[error("line is not JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("line is JSON but not an object")]
    NotAnObject,
}

pub fn parse_line(line: &[u8]) -> Result<Incoming, ParseError> {
    let value: Value = serde_json::from_slice(line)?;
    if !value.is_object() {
        return Err(ParseError::NotAnObject);
    }
    Ok(classify(value))
}

fn text(value: &Value, key: &str) -> Option<String> {
    value.get(key)?.as_str().map(str::to_owned)
}

fn classify(value: Value) -> Incoming {
    let kind = text(&value, "type").unwrap_or_default();
    match kind.as_str() {
        "control_response" => control_response(&value).unwrap_or(Incoming::Unknown(value)),
        "control_request" => control_request(&value).unwrap_or(Incoming::Unknown(value)),
        "control_cancel_request" => match text(&value, "request_id") {
            Some(id) => Incoming::ControlCancel { id },
            None => Incoming::Unknown(value),
        },
        "system" => {
            let subtype = text(&value, "subtype").unwrap_or_default();
            Incoming::Stream(StreamKind::System(subtype), value)
        }
        "stream_event" => Incoming::Stream(StreamKind::Partial, value),
        "assistant" => Incoming::Stream(StreamKind::Assistant, value),
        "user" => Incoming::Stream(StreamKind::User, value),
        "result" => Incoming::Stream(StreamKind::Result, value),
        _ => Incoming::Unknown(value),
    }
}

fn control_response(value: &Value) -> Option<Incoming> {
    let response = value.get("response")?;
    let id = text(response, "request_id")?;
    let result = match response.get("subtype")?.as_str()? {
        "success" => Ok(response.get("response").cloned().unwrap_or(Value::Null)),
        "error" => Err(text(response, "error").unwrap_or_else(|| "unspecified error".into())),
        _ => return None,
    };
    Some(Incoming::ControlResponse { id, result })
}

fn control_request(value: &Value) -> Option<Incoming> {
    let id = text(value, "request_id")?;
    let raw = value.get("request")?;
    let subtype = text(raw, "subtype")?;
    let other = || HostRequest::Other { subtype: subtype.clone(), raw: raw.clone() };
    let request = match subtype.as_str() {
        // A malformed approval stays visible as `Other`. It must never turn into an approval.
        "can_use_tool" => serde_json::from_value(raw.clone())
            .map_or_else(|_| other(), |approval| HostRequest::CanUseTool(Box::new(approval))),
        "mcp_message" => match (text(raw, "server_name"), raw.get("message")) {
            (Some(server), Some(message)) => HostRequest::Mcp { server, message: message.clone() },
            _ => other(),
        },
        _ => other(),
    };
    Some(Incoming::ControlRequest { id, request })
}

/// The user's answer to a [`ToolApproval`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "behavior", rename_all = "lowercase")]
pub enum Decision {
    #[serde(rename_all = "camelCase")]
    Allow {
        updated_input: Value,
        updated_permissions: Vec<Value>,
    },
    Deny {
        message: String,
    },
}

/// Builders for what the host writes. Each result is one line without its newline.
pub mod outgoing {
    use super::{Value, json};

    pub fn control_request(id: &str, subtype: &str, fields: Value) -> Value {
        let mut request = match fields {
            Value::Object(map) => map,
            _ => Default::default(),
        };
        request.insert("subtype".into(), subtype.into());
        json!({"type": "control_request", "request_id": id, "request": request})
    }

    pub fn success(id: &str, response: Value) -> Value {
        json!({"type": "control_response",
               "response": {"subtype": "success", "request_id": id, "response": response}})
    }

    pub fn error(id: &str, message: &str) -> Value {
        json!({"type": "control_response",
               "response": {"subtype": "error", "request_id": id, "error": message}})
    }

    /// `content` is a list of content blocks, such as `[{"type":"text","text":"hi"}]`.
    pub fn user_message(uuid: &str, content: Value) -> Value {
        json!({"type": "user", "uuid": uuid, "parent_tool_use_id": null,
               "message": {"role": "user", "content": content}})
    }

    /// Like `user_message`, but Claude reads it only after the turn that is running has ended.
    /// Without a priority it is read at the next step of that turn; `now` would stop the turn.
    pub fn user_message_later(uuid: &str, content: Value) -> Value {
        json!({"type": "user", "uuid": uuid, "parent_tool_use_id": null, "priority": "later",
               "message": {"role": "user", "content": content}})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn success_and_error_responses() {
        let ok = br#"{"type":"control_response","response":{"subtype":"success","request_id":"a","response":{"x":1}}}"#;
        assert_eq!(
            parse_line(ok).unwrap(),
            Incoming::ControlResponse { id: "a".into(), result: Ok(json!({"x": 1})) }
        );
        let bad = br#"{"type":"control_response","response":{"subtype":"error","request_id":"a","error":"no"}}"#;
        assert_eq!(
            parse_line(bad).unwrap(),
            Incoming::ControlResponse { id: "a".into(), result: Err("no".into()) }
        );
    }

    #[test]
    fn approval_keeps_unknown_fields() {
        let line = br#"{"type":"control_request","request_id":"r","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"ls"},"new_field":7}}"#;
        let Incoming::ControlRequest { request: HostRequest::CanUseTool(approval), .. } =
            parse_line(line).unwrap()
        else {
            panic!("wrong variant")
        };
        assert_eq!(approval.tool_name, "Bash");
        assert_eq!(approval.extra.get("new_field"), Some(&json!(7)));
    }

    #[test]
    fn malformed_approval_is_not_an_approval() {
        let line = br#"{"type":"control_request","request_id":"r","request":{"subtype":"can_use_tool","input":{}}}"#;
        assert!(matches!(
            parse_line(line).unwrap(),
            Incoming::ControlRequest { request: HostRequest::Other { .. }, .. }
        ));
    }

    #[test]
    fn unknown_and_damaged_lines() {
        assert!(matches!(parse_line(br#"{"type":"future"}"#).unwrap(), Incoming::Unknown(_)));
        assert!(matches!(parse_line(br#"{"no":"type"}"#).unwrap(), Incoming::Unknown(_)));
        assert!(matches!(parse_line(br#"{"type":"assis"#), Err(ParseError::Json(_))));
        assert!(matches!(parse_line(b"[1]"), Err(ParseError::NotAnObject)));
    }

    #[test]
    fn decisions_use_the_cli_field_names() {
        let allow = Decision::Allow { updated_input: json!({"a": 1}), updated_permissions: vec![] };
        assert_eq!(
            serde_json::to_value(allow).unwrap(),
            json!({"behavior": "allow", "updatedInput": {"a": 1}, "updatedPermissions": []})
        );
        assert_eq!(
            serde_json::to_value(Decision::Deny { message: "no".into() }).unwrap(),
            json!({"behavior": "deny", "message": "no"})
        );
    }
}
