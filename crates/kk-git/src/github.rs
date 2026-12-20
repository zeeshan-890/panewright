//! Pull requests, through GitHub's own program if it is installed.

use std::path::Path;

use kk_ipc::{PullRequest, PullRequests};
use serde_json::Value;

use crate::run::gh;
use crate::{GitError, Repository};

const FIELDS: &str = "number,title,author,headRefName,isDraft,url,reviewDecision,statusCheckRollup";

pub async fn pull_requests(place: &Repository) -> PullRequests {
    let args = ["pr", "list", "--limit", "50", "--json", FIELDS];
    match gh(&place.root, &args, None).await {
        Ok(text) => PullRequests { problem: None, list: parse(&text) },
        Err(error) => PullRequests { problem: Some(error.to_string()), list: Vec::new() },
    }
}

fn parse(text: &str) -> Vec<PullRequest> {
    let all: Vec<Value> = serde_json::from_str(text).unwrap_or_default();
    all.iter().filter_map(one).collect()
}

fn one(value: &Value) -> Option<PullRequest> {
    let text = |path: &str| value.pointer(path).and_then(Value::as_str).unwrap_or_default();
    let url = text("/url");
    Some(PullRequest {
        number: u32::try_from(value.get("number")?.as_u64()?).ok()?,
        title: text("/title").into(),
        author: text("/author/login").into(),
        branch: text("/headRefName").into(),
        draft: value.get("isDraft").and_then(Value::as_bool).unwrap_or(false),
        url: if url.starts_with("https://") { url.into() } else { String::new() },
        passed: passed(value.get("statusCheckRollup").and_then(Value::as_array)),
        approved: match text("/reviewDecision") {
            "APPROVED" => Some(true),
            "CHANGES_REQUESTED" => Some(false),
            _ => None,
        },
    })
}

fn passed(checks: Option<&Vec<Value>>) -> Option<bool> {
    let results: Vec<&str> = checks?
        .iter()
        .map(|check| {
            let text = |name| check.get(name).and_then(Value::as_str).unwrap_or_default();
            // Old checks have a state, new ones a conclusion that is empty while they run.
            if text("state").is_empty() { text("conclusion") } else { text("state") }
        })
        .collect();
    if results.iter().any(|r| matches!(*r, "FAILURE" | "ERROR" | "TIMED_OUT" | "CANCELLED")) {
        return Some(false);
    }
    let done = |result: &&str| matches!(*result, "SUCCESS" | "NEUTRAL" | "SKIPPED");
    (!results.is_empty() && results.iter().all(done)).then_some(true)
}

/// Returns the address of the new pull request.
pub async fn create_pull_request(
    root: &Path,
    title: &str,
    text: &str,
    draft: bool,
) -> Result<String, GitError> {
    let title = format!("--title={title}");
    let mut args = vec!["pr", "create", &title, "--body-file=-"];
    if draft {
        args.push("--draft");
    }
    let said = gh(root, &args, Some(text.as_bytes())).await?;
    let address = said.lines().rev().find(|line| line.starts_with("https://"));
    Ok(address.unwrap_or_default().to_owned())
}

pub async fn check_out(root: &Path, number: u32) -> Result<(), GitError> {
    gh(root, &["pr", "checkout", &number.to_string()], None).await.map(drop)
}

#[cfg(test)]
#[allow(clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn pull_requests_are_read() {
        let text = r#"[{"number":7,"title":"Fix","author":{"login":"a"},"headRefName":"fix",
            "isDraft":true,"url":"https://github.com/a/b/pull/7","reviewDecision":"APPROVED",
            "statusCheckRollup":[{"conclusion":"SUCCESS"},{"state":"SUCCESS"}]},
            {"number":8,"title":"New","author":{"login":"b"},"headRefName":"new","isDraft":false,
            "url":"file:///x","reviewDecision":"","statusCheckRollup":[{"conclusion":""}]}]"#;
        let list = parse(text);
        let first = &list[0];
        assert_eq!((first.passed, first.approved, first.draft), (Some(true), Some(true), true));
        assert_eq!((list[1].passed, list[1].url.as_str()), (None, ""));
    }
}
