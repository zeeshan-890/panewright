#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::path::PathBuf;
use std::time::{Duration, Instant};

use kk_claude::{Event, Launch, PermissionMode, SessionError, SessionHandle, start};
use kk_proto::{Incoming, StreamKind};
use serde_json::{Value, json};
use tokio::sync::mpsc::Receiver;
use tokio::time::timeout;

fn run(script: &str) -> (SessionHandle, Receiver<Event>) {
    let folder = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(script);
    std::fs::create_dir_all(&folder).expect("test folder");
    start(&Launch {
        program: env!("CARGO_BIN_EXE_fake-claude").into(),
        folder,
        mode: PermissionMode::Ask,
        allow_full: false,
        resume: None,
        resume_at: None,
        effort: None,
        chrome: false,
        claimed_mcp: Vec::new(),
        suggestions: false,
        save_transcript: false,
    })
    .expect("start")
}

async fn next(events: &mut Receiver<Event>) -> Event {
    timeout(Duration::from_secs(20), events.recv()).await.expect("in time").expect("open")
}

fn hello() -> Value {
    json!([{"type": "text", "text": "hi"}])
}

#[tokio::test]
async fn request_then_clean_close() {
    let (session, mut events) = run("normal");
    assert_eq!(session.initialize().await.expect("answer")["fake"], true);
    assert!(session.stats().expect("stats").private_bytes > 0);
    session.close().await.expect("close");
    assert!(matches!(next(&mut events).await, Event::Exited { code: Some(0), .. }));
    assert!(matches!(session.initialize().await, Err(SessionError::Ended)));
}

#[tokio::test]
async fn no_answer_times_out_and_is_forgotten() {
    let (session, _events) = run("silent");
    let result = session.request("get_usage", Value::Null, Duration::from_millis(200)).await;
    assert!(matches!(result, Err(SessionError::TimedOut(_))));
    session.close().await.expect("close");
}

#[tokio::test]
async fn crash_wakes_waiting_requests_and_keeps_stderr() {
    let (session, mut events) = run("crash");
    assert!(matches!(session.initialize().await, Err(SessionError::Ended)));
    let Event::Exited { code, stderr } = next(&mut events).await else { panic!("not exited") };
    assert_eq!(code, Some(3));
    assert!(stderr.contains("scripted crash"));
}

#[tokio::test]
async fn damaged_and_unknown_lines_do_not_end_the_session() {
    let (session, mut events) = run("damaged");
    session.send("00000000-0000-4000-8000-00000000000a", hello()).await.expect("send");
    assert!(matches!(next(&mut events).await, Event::Damaged(_)));
    assert!(matches!(next(&mut events).await, Event::Message(Incoming::Unknown(_))));
    assert!(matches!(
        next(&mut events).await,
        Event::Message(Incoming::Stream(StreamKind::Result, _))
    ));
    session.close().await.expect("close");
}

#[tokio::test]
async fn a_flood_arrives_complete_and_in_order() {
    let (session, mut events) = run("flood");
    session.send("00000000-0000-4000-8000-00000000000a", hello()).await.expect("send");
    let mut expected = 0;
    loop {
        match next(&mut events).await {
            Event::Message(Incoming::Stream(StreamKind::Partial, raw)) => {
                assert_eq!(raw["number"], expected);
                expected += 1;
            }
            Event::Message(Incoming::Stream(StreamKind::Result, _)) => break,
            other => panic!("unexpected {other:?}"),
        }
    }
    assert_eq!(expected, 20_000);
    session.close().await.expect("close");
}

#[tokio::test]
async fn a_process_that_ignores_close_is_ended_by_force() {
    let (session, _events) = run("stubborn");
    session.initialize().await.expect("answer");
    let begun = Instant::now();
    session.close().await.expect("close");
    assert!(begun.elapsed() < Duration::from_secs(9));
    assert_eq!(session.stats().expect("stats").processes, 0);
}
