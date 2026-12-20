//! Keeps the window connected to the host: starts it if needed and reconnects if it is gone.

use std::collections::HashMap;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use kk_ipc::{
    Call, Frame, FromHost, HostEvent, Phase, ToHost, VERSION, read_any, read_frame, write_frame,
};
use kk_platform::spawn_detached;
use serde_json::{Value, json};
use tauri::ipc::{Channel, InvokeResponseBody};
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient};
use tokio::sync::{Notify, mpsc, oneshot};
use tokio::time::{sleep, timeout};

const RESTART_PAUSE: Duration = Duration::from_secs(5);

struct Request {
    call: Call,
    reply: oneshot::Sender<Result<Value, String>>,
}

/// The page's two channels: one for events, one for what terminals draw.
struct Page {
    events: Channel<Value>,
    terminals: Channel<InvokeResponseBody>,
}

pub struct Bridge {
    requests: mpsc::Sender<Request>,
    page: Arc<Mutex<Option<Page>>>,
    /// A page that loads again needs everything again, which a new connection gives it.
    reconnect: Arc<Notify>,
    busy: Arc<AtomicBool>,
    /// Folders given on the command line before the page could receive them.
    folders: Mutex<Vec<String>>,
}

impl Bridge {
    pub fn start() -> Self {
        let (requests, queue) = mpsc::channel(64);
        let bridge = Self {
            requests,
            page: Arc::default(),
            reconnect: Arc::default(),
            busy: Arc::default(),
            folders: Mutex::default(),
        };
        let link = Link {
            page: bridge.page.clone(),
            reconnect: bridge.reconnect.clone(),
            busy: bridge.busy.clone(),
        };
        tauri::async_runtime::spawn(link.run(queue));
        bridge
    }

    pub fn attach(&self, events: Channel<Value>, terminals: Channel<InvokeResponseBody>) {
        *self.page.lock().unwrap_or_else(PoisonError::into_inner) =
            Some(Page { events, terminals });
        self.reconnect.notify_one();
        for folder in
            std::mem::take(&mut *self.folders.lock().unwrap_or_else(PoisonError::into_inner))
        {
            self.open(folder);
        }
    }

    /// Shows a folder in the window, as `karkhana <folder>` asks for.
    pub fn open(&self, folder: String) {
        match &*self.page.lock().unwrap_or_else(PoisonError::into_inner) {
            Some(page) => {
                let _ = page.events.send(json!({"event": "open", "folder": folder}));
            }
            None => {
                let mut folders = self.folders.lock().unwrap_or_else(PoisonError::into_inner);
                folders.truncate(9);
                folders.push(folder);
            }
        }
    }

    /// Opens a session in the window, after a click on a notification.
    pub fn show(&self, session: &str) {
        if let Some(page) = &*self.page.lock().unwrap_or_else(PoisonError::into_inner) {
            let _ = page.events.send(json!({"event": "show", "session": session}));
        }
    }

    pub async fn call(&self, call: Call) -> Result<Value, String> {
        let gone = "The background service is not available. Trying to reconnect.";
        let (reply, answer) = oneshot::channel();
        self.requests.send(Request { call, reply }).await.map_err(|_| gone)?;
        answer.await.map_err(|_| gone)?
    }

    /// Whether any session is working or waiting for the user, or a terminal runs something.
    pub fn is_busy(&self) -> bool {
        self.busy.load(Ordering::Relaxed)
    }
}

struct Link {
    page: Arc<Mutex<Option<Page>>>,
    reconnect: Arc<Notify>,
    busy: Arc<AtomicBool>,
}

impl Link {
    fn tell_page(&self, message: Value) {
        if let Some(page) = &*self.page.lock().unwrap_or_else(PoisonError::into_inner) {
            let _ = page.events.send(message);
        }
    }

    fn draw(&self, bytes: Vec<u8>) {
        if let Some(page) = &*self.page.lock().unwrap_or_else(PoisonError::into_inner) {
            let _ = page.terminals.send(InvokeResponseBody::Raw(bytes));
        }
    }

    async fn run(self, mut queue: mpsc::Receiver<Request>) {
        self.reconnect.notified().await; // nothing to show before the page is there
        let mut started: Option<Instant> = None;
        loop {
            let error = match connect().await {
                Ok(pipe) => {
                    started = None;
                    self.tell_page(json!({"event": "connection", "problem": null}));
                    match self.serve(pipe, &mut queue).await {
                        Ok(()) => continue, // the page was reloaded
                        Err(error) => error,
                    }
                }
                Err(error) => error,
            };
            self.busy.store(false, Ordering::Relaxed);
            if error.kind() == io::ErrorKind::Unsupported {
                self.tell_page(json!({"event": "connection", "problem": error.to_string()}));
                sleep(RESTART_PAUSE).await;
                continue;
            }
            if started.is_none_or(|at| at.elapsed() > RESTART_PAUSE) {
                let first = started.is_none();
                started = Some(Instant::now());
                let result =
                    std::env::current_exe().and_then(|exe| spawn_detached(&exe, &["host"]));
                if !first || result.is_err() {
                    let problem = format!("The background service does not start: {error}");
                    self.tell_page(json!({"event": "connection", "problem": problem}));
                }
            }
            sleep(Duration::from_millis(100)).await;
        }
    }

    async fn serve(
        &self,
        pipe: NamedPipeClient,
        queue: &mut mpsc::Receiver<Request>,
    ) -> io::Result<()> {
        let (mut input, mut output) = tokio::io::split(pipe);
        let (sender, mut messages) = mpsc::channel(64);
        // Reading a frame must not be cancelled half way, so it has its own task.
        let reading = tauri::async_runtime::spawn(async move {
            loop {
                let message = read_any::<_, FromHost>(&mut input).await;
                let ended = message.is_err();
                if sender.send(message).await.is_err() || ended {
                    return;
                }
            }
        });
        let mut waiting: HashMap<u64, oneshot::Sender<Result<Value, String>>> = HashMap::new();
        let mut next = 1;
        let result = loop {
            tokio::select! {
                message = messages.recv() => match message {
                    Some(Ok(Frame::Message(FromHost::Reply { id, result }))) => {
                        if let Some(reply) = waiting.remove(&id) {
                            let _ = reply.send(result);
                        }
                    }
                    Some(Ok(Frame::Message(FromHost::Event { event }))) => {
                        self.note(&event);
                        self.tell_page(serde_json::to_value(event)?);
                    }
                    Some(Ok(Frame::Message(FromHost::Welcome { .. }))) => {}
                    Some(Ok(Frame::Raw(bytes))) => self.draw(bytes),
                    Some(Err(error)) => break Err(error),
                    None => break Err(io::ErrorKind::BrokenPipe.into()),
                },
                request = queue.recv() => {
                    let Some(Request { call, reply }) = request else { break Ok(()) };
                    let message = ToHost::Call { id: next, call };
                    waiting.insert(next, reply);
                    next += 1;
                    if let Err(error) = write_frame(&mut output, &message).await {
                        break Err(error);
                    }
                }
                () = self.reconnect.notified() => break Ok(()),
            }
        };
        reading.abort();
        result
    }

    fn note(&self, event: &HostEvent) {
        if let HostEvent::State { state } = event {
            let quiet = [Phase::Asleep, Phase::Idle, Phase::Crashed];
            let busy = state.sessions.iter().any(|session| !quiet.contains(&session.phase))
                || state.terminals.iter().any(|terminal| terminal.running)
                // Set times pass only while the app runs, so closing leaves it in the tray.
                || state.prompts.iter().any(|prompt| prompt.schedule.is_some());
            self.busy.store(busy, Ordering::Relaxed);
        }
    }
}

async fn connect() -> io::Result<NamedPipeClient> {
    let data: PathBuf = kk_store::data_folder();
    let mut pipe = ClientOptions::new().open(kk_host::pipe_name(&data))?;
    let token = tokio::fs::read_to_string(data.join("host.token")).await?;
    write_frame(&mut pipe, &ToHost::Hello { version: VERSION, token }).await?;
    match timeout(Duration::from_secs(5), read_frame(&mut pipe)).await?? {
        FromHost::Welcome { version: VERSION } => Ok(pipe),
        _ => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Another version of Karkhana is still running in the background. Quit it first.",
        )),
    }
}
