use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use kk_ipc::{Details, HostEvent, Session, State};
use tokio::sync::watch;

use crate::transcript::Transcript;

/// The current picture of everything, as the window should show it. Session actors write to it;
/// connections read from it. The lock is held only for short, synchronous updates.
pub struct Board {
    inner: Mutex<Inner>,
    changed: watch::Sender<u64>,
}

#[derive(Default)]
struct Inner {
    state: State,
    state_revision: u64,
    transcripts: HashMap<String, Transcript>,
    /// By project, because all sessions of a project have the same commands.
    details: HashMap<String, Details>,
}

/// What one window has already received.
#[derive(Default)]
pub struct Seen {
    state: u64,
    transcripts: HashMap<String, u64>,
}

impl Board {
    pub fn new(state: State) -> Self {
        let inner = Inner { state, state_revision: 1, ..Inner::default() };
        Self { inner: Mutex::new(inner), changed: watch::Sender::new(0) }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    fn announce(&self) {
        self.changed.send_modify(|count| *count += 1);
    }

    pub fn read<T>(&self, read: impl FnOnce(&State) -> T) -> T {
        read(&self.lock().state)
    }

    /// Changes the state. Nothing is announced if it stays the same.
    pub fn update(&self, edit: impl FnOnce(&mut State)) {
        {
            let mut inner = self.lock();
            let before = inner.state.clone();
            edit(&mut inner.state);
            if inner.state == before {
                return;
            }
            inner.state_revision += 1;
        }
        self.announce();
    }

    pub fn put_session(&self, session: Session) {
        self.update(|state| match state.sessions.iter_mut().find(|s| s.id == session.id) {
            Some(slot) => *slot = session,
            None => state.sessions.push(session),
        });
    }

    pub fn remove_session(&self, id: &str) {
        self.lock().transcripts.remove(id);
        self.update(|state| state.sessions.retain(|session| session.id != id));
    }

    pub fn transcript<T>(&self, id: &str, edit: impl FnOnce(&mut Transcript) -> T) -> T {
        let result = edit(self.lock().transcripts.entry(id.to_owned()).or_default());
        self.announce();
        result
    }

    pub fn set_details(&self, project: &str, details: Details) {
        self.lock().details.insert(project.to_owned(), details);
    }

    pub fn edit_details(&self, project: &str, edit: impl FnOnce(&mut Details)) {
        edit(self.lock().details.entry(project.to_owned()).or_default());
    }

    pub fn details(&self, project: &str) -> Details {
        self.lock().details.get(project).cloned().unwrap_or_default()
    }

    /// Everything a window needs to catch up, however far behind it is.
    pub fn news(&self, seen: &mut Seen, watched: &[String]) -> Vec<HostEvent> {
        let inner = self.lock();
        let mut events = Vec::new();
        if seen.state != inner.state_revision {
            seen.state = inner.state_revision;
            events.push(HostEvent::State { state: Box::new(inner.state.clone()) });
        }
        // A session that leaves the screen starts over when it returns.
        seen.transcripts.retain(|id, _| watched.contains(id));
        for id in watched {
            let Some(transcript) = inner.transcripts.get(id) else { continue };
            let known = seen.transcripts.get(id).copied();
            if let Some(changes) = transcript.changes_since(known) {
                seen.transcripts.insert(id.clone(), changes.revision);
                events.push(HostEvent::Items {
                    session: id.clone(),
                    reset: changes.reset,
                    items: changes.items,
                    earlier: transcript.earlier,
                });
            }
        }
        events
    }
}
