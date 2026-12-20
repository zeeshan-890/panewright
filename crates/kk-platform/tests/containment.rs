use std::process::Stdio;
use std::time::Duration;

use kk_platform::{spawn_contained, system_memory};
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::time::{sleep, timeout};

#[tokio::test]
async fn output_is_read_and_exit_is_seen() {
    let mut command = Command::new("cmd.exe");
    command.args(["/c", "echo hello"]).stdout(Stdio::piped());
    let mut started = spawn_contained(&mut command).expect("spawn");
    let mut text = String::new();
    started.child.stdout.take().expect("stdout").read_to_string(&mut text).await.expect("read");
    assert_eq!(text.trim(), "hello");
    assert!(started.child.wait().await.expect("wait").success());
}

#[tokio::test]
async fn terminating_the_job_ends_grandchildren() {
    // cmd starts ping, so the job must hold at least two processes.
    let mut command = Command::new("cmd.exe");
    command.args(["/c", "ping -n 60 127.0.0.1"]).stdout(Stdio::null());
    let mut started = spawn_contained(&mut command).expect("spawn");

    let mut stats = started.job.stats().expect("stats");
    for _ in 0..50 {
        if stats.processes >= 2 {
            break;
        }
        sleep(Duration::from_millis(100)).await;
        stats = started.job.stats().expect("stats");
    }
    assert!(stats.processes >= 2, "grandchild not in job: {stats:?}");
    assert!(stats.private_bytes > 0);

    started.job.terminate().expect("terminate");
    timeout(Duration::from_secs(5), started.child.wait()).await.expect("ended").expect("wait");
    sleep(Duration::from_millis(200)).await;
    assert_eq!(started.job.stats().expect("stats").processes, 0);
}

#[test]
fn system_memory_is_plausible() {
    let memory = system_memory().expect("memory");
    assert!(memory.total > 1 << 30);
    assert!(memory.free > 0 && memory.free < memory.total);
}
