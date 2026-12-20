//! What a terminal has drawn lately, and how far each window has read it.

use std::collections::{HashMap, VecDeque};

use crate::scan::Scanner;

/// Kept for windows that start looking later.
const KEEP: usize = 1024 * 1024;
/// How far a window may be behind before the program has to wait.
const MAX_BEHIND: u64 = 512 * 1024;
const MAX_CHUNK: usize = 64 * 1024;

/// A piece of output for one window.
#[derive(Debug, PartialEq)]
pub struct Chunk {
    /// Clear the terminal first; this starts from the beginning of what is kept.
    pub reset: bool,
    /// Seen by a window before. Questions in it were answered already and must not be again.
    pub old: bool,
    /// Where the piece ends, to be confirmed once it is drawn.
    pub end: u64,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Default)]
struct Viewer {
    sent: Option<u64>,
    seen: u64,
    /// Did not confirm in time, so the program no longer waits for it.
    stuck: bool,
}

#[derive(Debug, Default)]
pub struct Output {
    kept: VecDeque<u8>,
    /// Counts all bytes ever drawn.
    end: u64,
    /// How far any window has received it.
    shown: u64,
    viewers: HashMap<u64, Viewer>,
    pub scanner: Scanner,
}

impl Output {
    fn start(&self) -> u64 {
        self.end - self.kept.len() as u64
    }

    /// Whether the program should wait for a window.
    pub fn is_full(&self) -> bool {
        self.viewers.values().any(|viewer| {
            !viewer.stuck && viewer.sent.is_some() && self.end - viewer.seen >= MAX_BEHIND
        })
    }

    /// Stops waiting for windows that do not answer. They catch up later.
    pub fn give_up(&mut self) {
        for viewer in self.viewers.values_mut() {
            viewer.stuck |= self.end - viewer.seen >= MAX_BEHIND;
        }
    }

    /// Returns whether the title or address changed.
    pub fn add(&mut self, bytes: &[u8]) -> bool {
        self.kept.extend(bytes);
        self.end += bytes.len() as u64;
        self.kept.drain(..self.kept.len().saturating_sub(KEEP));
        self.scanner.read(bytes)
    }

    /// Starts or ends showing this to a window. `again` sends everything from the beginning.
    pub fn view(&mut self, viewer: u64, on: bool, again: bool) {
        if !on || again {
            self.viewers.remove(&viewer);
        }
        if on {
            self.viewers.entry(viewer).or_default();
        }
    }

    pub fn confirm(&mut self, viewer: u64, to: u64) {
        if let Some(viewer) = self.viewers.get_mut(&viewer) {
            viewer.seen = viewer.seen.max(to.min(self.end));
            viewer.stuck = false;
        }
    }

    /// The next piece for a window, unless it has everything or must confirm first.
    pub fn take(&mut self, id: u64) -> Option<Chunk> {
        let start = self.start();
        let (end, shown) = (self.end, self.shown);
        let viewer = self.viewers.get_mut(&id)?;
        let reset = viewer.sent.is_none_or(|sent| sent < start);
        let mut bytes = Vec::new();
        let mut from = viewer.sent.unwrap_or(start);
        if reset {
            from = start;
            if start > 0 {
                // Begins with a whole line, in the modes that the rest relies on.
                let line = self.kept.iter().take(MAX_CHUNK).position(|byte| *byte == b'\n');
                from += line.map_or(0, |at| at as u64 + 1);
                bytes.extend(self.scanner.modes().bytes());
            }
            viewer.seen = from;
        } else if from == end || from - viewer.seen >= MAX_BEHIND {
            return None;
        }
        let old = from < shown;
        let to = if old { shown } else { end }.min(from + MAX_CHUNK as u64);
        let range = (from - start) as usize..(to - start) as usize;
        bytes.extend(self.kept.range(range));
        viewer.sent = Some(to);
        self.shown = shown.max(to);
        Some(Chunk { reset, old, end: to, bytes })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(output: &mut Output, viewer: u64) -> (Vec<Chunk>, Vec<u8>) {
        let mut chunks = Vec::new();
        while let Some(chunk) = output.take(viewer) {
            output.confirm(viewer, chunk.end);
            chunks.push(chunk);
        }
        let bytes = chunks.iter().flat_map(|chunk| chunk.bytes.clone()).collect();
        (chunks, bytes)
    }

    #[test]
    fn each_window_gets_everything_once() {
        let mut output = Output::default();
        output.view(1, true, false);
        output.add(b"one ");
        let (chunks, bytes) = all(&mut output, 1);
        assert_eq!((chunks[0].reset, chunks[0].old, bytes), (true, false, b"one ".to_vec()));
        output.add(b"two");
        assert_eq!(all(&mut output, 1).1, b"two");
        assert_eq!(output.take(1), None);

        // A second window is told which part is old.
        output.add(b" three");
        output.view(2, true, false);
        let (chunks, bytes) = all(&mut output, 2);
        assert_eq!(bytes, b"one two three");
        let kinds: Vec<_> = chunks.iter().map(|chunk| (chunk.reset, chunk.old)).collect();
        assert_eq!(kinds, [(true, true), (false, false)]);

        output.view(2, true, true);
        assert_eq!(all(&mut output, 2).1, b"one two three");
    }

    #[test]
    fn a_slow_window_makes_the_program_wait_and_can_catch_up() {
        let mut output = Output::default();
        output.view(1, true, false);
        assert!(!output.is_full());
        output.add(&[b'x'; 10]);
        assert!(output.take(1).is_some());
        while !output.is_full() {
            output.add(&[b'x'; 60_000]);
        }
        output.give_up();
        assert!(!output.is_full());
        for _ in 0..30 {
            output.add(format!("{}\n", "y".repeat(59_999)).as_bytes());
        }
        assert!(output.kept.len() <= KEEP);
        // What it missed is gone, so it starts again at a line.
        output.confirm(1, 10);
        let (chunks, bytes) = all(&mut output, 1);
        assert!(chunks[0].reset && bytes.len() > KEEP - 60_001);
        assert_eq!(bytes[0], b'y');
        assert!(!output.is_full());
    }

    #[test]
    fn unconfirmed_output_is_limited() {
        let mut output = Output::default();
        output.view(1, true, false);
        output.add(&vec![b'x'; KEEP]);
        let mut sent = 0;
        while let Some(chunk) = output.take(1) {
            sent += chunk.bytes.len();
        }
        assert_eq!(sent as u64, MAX_BEHIND);
    }
}
