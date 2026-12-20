//! Questions of the editor in the words of the protocol, and the answers back.

use std::time::Duration;

use kk_ipc::{
    CallHelp, CodeAsk, CodeEdit, Problem, Severity, Span, Spot, Suggestion, SuggestionMore,
};
use serde_json::{Value, json};

/// More would not be looked at, and typing on narrows them down.
const MAX_SUGGESTIONS: usize = 200;
pub const MAX_PROBLEMS: usize = 200;

pub struct Question {
    pub method: &'static str,
    /// What the server must be able to do.
    pub needs: &'static str,
    pub params: Value,
    pub limit: Duration,
}

fn spot(at: Spot) -> Value {
    json!({"line": at.line, "character": at.column})
}

fn range(span: Span) -> Value {
    json!({"start": spot(span.from), "end": spot(span.to)})
}

/// The request for a question, unless it is about an earlier answer.
pub fn question(ask: &CodeAsk, uri: &str, problems: Vec<Value>) -> Option<Question> {
    let about = json!({"uri": uri});
    let here = |at: &Spot| json!({"textDocument": about, "position": spot(*at)});
    let seconds = Duration::from_secs;
    let make = |method, needs, params, limit| Some(Question { method, needs, params, limit });
    match ask {
        CodeAsk::Complete { at, trigger } => {
            let context = match trigger {
                Some(sign) => json!({"triggerKind": 2, "triggerCharacter": sign}),
                None => json!({"triggerKind": 1}),
            };
            let params = json!({"textDocument": about, "position": spot(*at), "context": context});
            make("textDocument/completion", "completionProvider", params, seconds(10))
        }
        CodeAsk::Hover { at } => make("textDocument/hover", "hoverProvider", here(at), seconds(10)),
        CodeAsk::Call { at } => {
            let method = "textDocument/signatureHelp";
            make(method, "signatureHelpProvider", here(at), seconds(5))
        }
        CodeAsk::Definition { at } => {
            make("textDocument/definition", "definitionProvider", here(at), seconds(20))
        }
        CodeAsk::TypeDefinition { at } => {
            make("textDocument/typeDefinition", "typeDefinitionProvider", here(at), seconds(20))
        }
        CodeAsk::Implementations { at } => {
            make("textDocument/implementation", "implementationProvider", here(at), seconds(30))
        }
        CodeAsk::References { at } => {
            let context = json!({"includeDeclaration": true});
            let params = json!({"textDocument": about, "position": spot(*at), "context": context});
            make("textDocument/references", "referencesProvider", params, seconds(60))
        }
        CodeAsk::Rename { at, name } => {
            let params = json!({"textDocument": about, "position": spot(*at), "newName": name});
            make("textDocument/rename", "renameProvider", params, seconds(60))
        }
        CodeAsk::Format { tab, spaces } => {
            let options = json!({"tabSize": tab, "insertSpaces": spaces});
            let params = json!({"textDocument": about, "options": options});
            make("textDocument/formatting", "documentFormattingProvider", params, seconds(20))
        }
        CodeAsk::Fixes { span } => {
            let params = json!({"textDocument": about, "range": range(*span),
                "context": {"diagnostics": problems, "triggerKind": 1}});
            make("textDocument/codeAction", "codeActionProvider", params, seconds(10))
        }
        CodeAsk::More { .. } | CodeAsk::Fix { .. } => None,
    }
}

// ----- reading answers -----

fn text<'a>(value: &'a Value, path: &str) -> &'a str {
    value.pointer(path).and_then(Value::as_str).unwrap_or_default()
}

fn number(value: &Value, path: &str) -> Option<u32> {
    value.pointer(path)?.as_u64()?.try_into().ok()
}

pub fn read_span(range: &Value) -> Option<Span> {
    let spot = |name: &str| {
        let line = number(range, &format!("/{name}/line"))?;
        Some(Spot { line, column: number(range, &format!("/{name}/character"))? })
    };
    Some(Span { from: spot("start")?, to: spot("end")? })
}

/// Text that is Markdown, or code with the name of its language, or a list of these.
pub fn markdown(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(list) => {
            let parts: Vec<String> = list.iter().map(markdown).filter(|p| !p.is_empty()).collect();
            parts.join("\n\n")
        }
        Value::Object(_) if value.get("language").is_some() => {
            format!("```{}\n{}\n```", text(value, "/language"), text(value, "/value"))
        }
        Value::Object(_) => text(value, "/value").to_owned(),
        _ => String::new(),
    }
}

fn kind(number: u64) -> &'static str {
    match number {
        2 | 3 => "function",
        4 | 7 | 8 | 22 => "class",
        5 | 10 => "property",
        6 => "variable",
        9 => "namespace",
        13 | 20 => "enum",
        14 => "keyword",
        15 => "snippet",
        17 | 19 => "file",
        21 => "constant",
        25 => "type",
        _ => "text",
    }
}

/// Whether the letters of `typed` appear in this order. Smaller is better.
fn fit(typed: &str, name: &str) -> Option<u32> {
    let name = name.to_lowercase();
    if name.starts_with(typed) {
        return Some(0);
    }
    let mut letters = name.chars();
    typed.chars().all(|letter| letters.any(|other| other == letter)).then_some(1)
}

/// The suggestions worth showing for what was typed, best first, and whether there are others.
pub fn suggestions(items: &[Value], typed: &str) -> (Vec<Suggestion>, bool) {
    let typed = typed.to_lowercase();
    let mut fitting: Vec<(u32, &str, usize, &Value)> = items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| {
            let label = text(item, "/label");
            let name = item.get("filterText").and_then(Value::as_str).unwrap_or(label);
            let sort = item.get("sortText").and_then(Value::as_str).unwrap_or(label);
            Some((fit(&typed, name)?, sort, index, item))
        })
        .collect();
    let cut = fitting.len() > MAX_SUGGESTIONS;
    fitting.sort_by(|a, b| (a.0, a.1, a.2).cmp(&(b.0, b.1, b.2)));
    let list = fitting.into_iter().take(MAX_SUGGESTIONS).map(|(_, _, index, item)| {
        let label = text(item, "/label").to_owned();
        let edit = item.get("textEdit");
        let insert = edit.map(|edit| text(edit, "/newText"));
        let insert = insert.or_else(|| item.get("insertText").and_then(Value::as_str));
        let place = edit.and_then(|edit| edit.get("range").or_else(|| edit.get("insert")));
        let about = [text(item, "/labelDetails/detail"), text(item, "/labelDetails/description")];
        let detail =
            if about.concat().is_empty() { text(item, "/detail").into() } else { about.join(" ") };
        let old = item.get("tags").and_then(Value::as_array);
        Suggestion {
            index: index as u32,
            detail: detail.trim().chars().take(200).collect(),
            kind: kind(item.get("kind").and_then(Value::as_u64).unwrap_or(0)).into(),
            filter: item.get("filterText").and_then(Value::as_str).unwrap_or(&label).into(),
            insert: insert.unwrap_or(&label).to_owned(),
            snippet: number(item, "/insertTextFormat") == Some(2),
            span: place.and_then(read_span),
            deprecated: old.is_some_and(|tags| tags.contains(&json!(1)))
                || item.get("deprecated").and_then(Value::as_bool) == Some(true),
            label,
        }
    });
    (list.collect(), cut)
}

pub fn more(item: &Value) -> SuggestionMore {
    SuggestionMore {
        detail: text(item, "/detail").chars().take(1000).collect(),
        text: item.get("documentation").map(markdown).unwrap_or_default(),
        edits: edits(item.get("additionalTextEdits").unwrap_or(&Value::Null)),
    }
}

pub fn edits(list: &Value) -> Vec<CodeEdit> {
    let one = |edit: &Value| {
        let span = read_span(edit.get("range")?)?;
        Some(CodeEdit { span, text: edit.get("newText")?.as_str()?.replace("\r\n", "\n") })
    };
    list.as_array().into_iter().flatten().filter_map(one).collect()
}

pub fn call_help(answer: &Value) -> Option<CallHelp> {
    let list = answer.get("signatures")?.as_array()?;
    let active = number(answer, "/activeSignature").unwrap_or(0) as usize;
    let call = list.get(active).or_else(|| list.first())?;
    let label = text(call, "/label").to_owned();
    let which = number(call, "/activeParameter").or_else(|| number(answer, "/activeParameter"));
    let parameter = call.get("parameters").and_then(|list| list.get(which.unwrap_or(0) as usize));
    let about = parameter.and_then(|parameter| parameter.get("documentation"));
    let (from, to) = match parameter.and_then(|parameter| parameter.get("label")) {
        Some(Value::Array(_)) => {
            let at = |path| parameter.and_then(|parameter| number(parameter, path)).unwrap_or(0);
            (at("/label/0"), at("/label/1"))
        }
        Some(Value::String(name)) => match label.find(name.as_str()) {
            Some(start) => {
                let units = |text: &str| text.encode_utf16().count() as u32;
                let from = units(label.get(..start).unwrap_or_default());
                (from, from + units(name))
            }
            None => (0, 0),
        },
        _ => (0, 0),
    };
    let docs = [about, call.get("documentation")].into_iter().flatten().map(markdown);
    let docs: Vec<String> = docs.filter(|text| !text.is_empty()).collect();
    Some(CallHelp { label, from, to, text: docs.join("\n\n") })
}

/// Where something is: addresses of files and the places in them.
pub fn places(answer: &Value) -> Vec<(String, Span)> {
    let one = |place: &Value| {
        let uri = place.get("uri").or_else(|| place.get("targetUri"))?.as_str()?;
        let range = place.get("range").or_else(|| place.get("targetSelectionRange"))?;
        Some((uri.to_owned(), read_span(range)?))
    };
    match answer {
        Value::Array(list) => list.iter().filter_map(one).collect(),
        other => one(other).into_iter().collect(),
    }
}

/// The edits of a change by file. An error if it also creates, moves or deletes files.
pub fn changes(edit: &Value) -> Result<Vec<(String, Vec<CodeEdit>)>, String> {
    let mut all: Vec<(String, Vec<CodeEdit>)> = Vec::new();
    let mut add = |uri: &str, list: &Value| {
        let list = edits(list);
        match all.iter_mut().find(|(known, _)| known == uri) {
            Some((_, known)) => known.extend(list),
            None => all.push((uri.to_owned(), list)),
        }
    };
    if let Some(list) = edit.get("documentChanges").and_then(Value::as_array) {
        for change in list {
            if change.get("kind").is_some() {
                return Err("This also creates or moves files, which is not supported.".into());
            }
            add(text(change, "/textDocument/uri"), change.get("edits").unwrap_or(&Value::Null));
        }
    } else if let Some(files) = edit.get("changes").and_then(Value::as_object) {
        files.iter().for_each(|(uri, list)| add(uri, list));
    }
    Ok(all)
}

pub fn problem(value: &Value) -> Option<Problem> {
    let code = match value.get("code") {
        Some(Value::String(code)) => code.clone(),
        Some(Value::Number(code)) => code.to_string(),
        _ => String::new(),
    };
    let tags = value.get("tags").and_then(Value::as_array);
    Some(Problem {
        span: read_span(value.get("range")?)?,
        severity: match value.get("severity").and_then(Value::as_u64) {
            Some(2) => Severity::Warning,
            Some(3) => Severity::Info,
            Some(4) => Severity::Hint,
            _ => Severity::Error,
        },
        text: text(value, "/message").chars().take(4000).collect(),
        source: format!("{} {code}", text(value, "/source")).trim().to_owned(),
        unused: tags.is_some_and(|tags| tags.contains(&json!(1))),
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn suggestions_are_chosen_by_what_was_typed() {
        let items = [
            json!({"label": "zebra"}),
            json!({"label": "parse_all", "sortText": "b", "insertTextFormat": 2,
                "textEdit": {"newText": "parse_all($1)", "range":
                    {"start": {"line": 1, "character": 2}, "end": {"line": 1, "character": 4}}}}),
            json!({"label": "parse", "sortText": "a", "kind": 3}),
            json!({"label": "compare"}),
        ];
        let (list, cut) = suggestions(&items, "PA");
        let labels: Vec<_> = list.iter().map(|item| (item.index, item.label.as_str())).collect();
        assert_eq!(labels, [(2, "parse"), (1, "parse_all"), (3, "compare")]);
        assert!(!cut && list[1].snippet && list[1].insert == "parse_all($1)");
        assert_eq!(list[1].span.unwrap().to, Spot { line: 1, column: 4 });
        let many: Vec<Value> = (0..300).map(|n| json!({"label": format!("a{n}")})).collect();
        let (list, cut) = suggestions(&many, "");
        assert!(cut && list.len() == MAX_SUGGESTIONS);
    }

    #[test]
    fn a_call_shows_its_active_parameter() {
        let answer = json!({"activeSignature": 0, "activeParameter": 1, "signatures": [{
            "label": "add(ü: number, b: string)", "documentation": "Adds.",
            "parameters": [{"label": "ü: number"}, {"label": "b: string"}]}]});
        let help = call_help(&answer).unwrap();
        let units: Vec<u16> = help.label.encode_utf16().collect();
        let part = &units[help.from as usize..help.to as usize];
        assert_eq!(String::from_utf16(part).unwrap(), "b: string");
        assert_eq!(help.text, "Adds.");
    }

    #[test]
    fn changes_by_file_and_unknown_operations() {
        let edit = json!({"range": {"start": {"line": 0, "character": 0},
            "end": {"line": 0, "character": 1}}, "newText": "x"});
        let one = json!({"textDocument": {"uri": "file:///a"}, "edits": [edit]});
        let all = changes(&json!({"documentChanges": [one, one]})).unwrap();
        assert_eq!((all.len(), all[0].1.len()), (1, 2));
        assert_eq!(changes(&json!({"changes": {"file:///a": [edit]}})).unwrap()[0].1.len(), 1);
        assert!(changes(&json!({"documentChanges": [{"kind": "create"}]})).is_err());
    }

    #[test]
    fn hover_text_in_all_its_forms() {
        let answer = json!([{"language": "rust", "value": "fn a()"}, "Does *a*.", ""]);
        assert_eq!(markdown(&answer), "```rust\nfn a()\n```\n\nDoes *a*.");
        assert_eq!(markdown(&json!({"kind": "markdown", "value": "x"})), "x");
    }
}
