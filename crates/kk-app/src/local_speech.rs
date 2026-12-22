//! Dictation on this PC with the Parakeet model. The window records the microphone and sends
//! the sound of the current phrase again and again while it is being said; nothing leaves the
//! machine.
//!
//! The model is held by a process of its own (`karkhana.exe speech`), started when the
//! microphone opens and ended when it closes, so its memory is only used while talking and a
//! crash in it cannot take the window with it.
//!
//! The library and the model are not part of Karkhana. Without them Windows does the dictation.
//!
//! To the process: a length of four bytes, then 16 kHz, one channel, sixteen bit sound.
//! From it: one line for each, `=` and the words, or `!` and what went wrong.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use kk_platform::{ContainedChild, Parakeet, spawn_contained};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, ChildStdout, Command};
use tokio::sync::{mpsc, oneshot};

/// The longest phrase that is taken: thirty seconds of 16 kHz sound.
const MAX_SOUND: usize = 16_000 * 2 * 30;
/// A phrase is a few lines. Anything longer is not what was said.
const MAX_TEXT: u64 = 16 * 1024;
/// Covers loading the model on a busy PC.
const LIMIT: Duration = Duration::from_secs(90);
/// The model is let go if the window stops asking without saying so.
const IDLE: Duration = Duration::from_secs(60);

fn folder() -> PathBuf {
    kk_store::data_folder().join("tools").join("whisper")
}

fn model() -> PathBuf {
    folder().join("models").join("parakeet-q4k.bin")
}

pub async fn installed() -> bool {
    let library = folder().join("bin").join("parakeet.dll");
    matches!(tokio::fs::try_exists(library).await, Ok(true))
        && matches!(tokio::fs::try_exists(model()).await, Ok(true))
}

// ----- the process that holds the model -----

/// The body of `karkhana.exe speech`. It ends when its input does.
pub fn serve() -> Result<(), String> {
    let threads = std::thread::available_parallelism().map_or(4, |count| count.get());
    // The real cores: more threads than those make it slower.
    let mut parakeet = Parakeet::load(&folder().join("bin"), &model(), (threads / 2).clamp(2, 8))
        .map_err(|error| error.to_string())?;
    let (mut input, mut output) = (std::io::stdin().lock(), std::io::stdout().lock());
    loop {
        let mut length = [0; 4];
        if input.read_exact(&mut length).is_err() {
            return Ok(());
        }
        let length = u32::from_le_bytes(length) as usize;
        if length > MAX_SOUND {
            return Err("too much sound".into());
        }
        let mut sound = vec![0; length];
        input.read_exact(&mut sound).map_err(|error| error.to_string())?;
        let line = match parakeet.write_down(&samples(&sound)) {
            Ok(text) => format!("={}", tidy(&text)),
            Err(error) => format!("!{error}"),
        };
        writeln!(output, "{}", line.replace(['\r', '\n'], " "))
            .and_then(|()| output.flush())
            .map_err(|error| error.to_string())?;
    }
}

fn samples(sound: &[u8]) -> Vec<f32> {
    let (pairs, _) = sound.as_chunks::<2>();
    pairs
        .iter()
        .map(|&pair| f32::from(i16::from_le_bytes(pair)) / 32768.0)
        .collect()
}

// ----- its owner -----

enum Ask {
    Open,
    Phrase(Vec<u8>, oneshot::Sender<Result<String, String>>),
    Close,
}

/// Talks to the task that owns the process.
pub struct Transcriber(mpsc::Sender<Ask>);

impl Default for Transcriber {
    fn default() -> Self {
        let (ask, asked) = mpsc::channel(4);
        tauri::async_runtime::spawn(own(asked));
        Self(ask)
    }
}

impl Transcriber {
    /// Starts loading the model, so that it is ready by the first word.
    pub async fn open(&self) {
        let _ = self.0.send(Ask::Open).await;
    }

    pub async fn close(&self) {
        let _ = self.0.send(Ask::Close).await;
    }

    /// Writes down the sound of a phrase, or of the part of it said so far.
    pub async fn write_down(&self, sound: Vec<u8>) -> Result<String, String> {
        if sound.len() > MAX_SOUND {
            return Err("That phrase is too long.".into());
        }
        let (reply, told) = oneshot::channel();
        let gone = |_| "Dictation has stopped.".to_owned();
        self.0.send(Ask::Phrase(sound, reply)).await.map_err(|error| gone(error.to_string()))?;
        told.await.map_err(|error| gone(error.to_string()))?
    }
}

struct Model {
    /// Ends the process when dropped.
    _process: ContainedChild,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

fn start() -> Result<Model, String> {
    let failed = |error: std::io::Error| format!("The speech model did not start: {error}");
    let mut command = Command::new(std::env::current_exe().map_err(failed)?);
    command.arg("speech").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut process = spawn_contained(&mut command).map_err(failed)?;
    let input = process.child.stdin.take().ok_or("The speech model has no input.")?;
    let output = process.child.stdout.take().ok_or("The speech model has no output.")?;
    Ok(Model { _process: process, input, output: BufReader::new(output) })
}

async fn exchange(model: &mut Model, sound: &[u8]) -> Result<String, String> {
    let lost = |error: std::io::Error| format!("The speech model stopped: {error}");
    let length = u32::try_from(sound.len()).map_err(|error| error.to_string())?;
    model.input.write_all(&length.to_le_bytes()).await.map_err(lost)?;
    model.input.write_all(sound).await.map_err(lost)?;
    model.input.flush().await.map_err(lost)?;
    let mut line = String::new();
    (&mut model.output).take(MAX_TEXT).read_line(&mut line).await.map_err(lost)?;
    let line = line.trim_end();
    match (line.strip_prefix('='), line.strip_prefix('!')) {
        (Some(words), _) => Ok(words.to_owned()),
        (None, Some(why)) => Err(why.to_owned()),
        (None, None) => Err("The speech model stopped.".into()),
    }
}

async fn own(mut asked: mpsc::Receiver<Ask>) {
    let mut model: Option<Model> = None;
    loop {
        let next = match tokio::time::timeout(IDLE, asked.recv()).await {
            Ok(Some(next)) => next,
            Ok(None) => return,
            Err(_) => {
                model = None;
                continue;
            }
        };
        match next {
            Ask::Close => model = None,
            // A failure shows at the first phrase, which tries again.
            Ask::Open => model = model.or_else(|| start().ok()),
            Ask::Phrase(sound, reply) => {
                let heard = match model.take().map_or_else(start, Ok) {
                    Ok(mut running) => {
                        match tokio::time::timeout(LIMIT, exchange(&mut running, &sound)).await {
                            Ok(Ok(words)) => {
                                model = Some(running);
                                Ok(words)
                            }
                            Ok(Err(why)) => Err(why),
                            Err(_) => Err("The speech model took too long.".into()),
                        }
                    }
                    Err(why) => Err(why),
                };
                // Nobody waits if dictation was cancelled.
                let _ = reply.send(heard);
            }
        }
    }
}

/// Takes out "um" and "uh", and words said twice while thinking.
fn tidy(text: &str) -> String {
    const FILLERS: [&str; 8] = ["um", "umm", "uh", "uhh", "uhm", "erm", "hmm", "mm"];
    // Only words that are not said twice on purpose. "had had" and "very very" stay.
    const STUTTERS: [&str; 16] = [
        "the", "a", "an", "i", "to", "and", "of", "is", "it", "in", "we", "you", "so", "on",
        "for", "but",
    ];
    let bare = |word: &str| word.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
    let mut kept: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        let plain = bare(word);
        if FILLERS.contains(&plain.as_str()) {
            // The end of the sentence stays when the filler was its last word.
            if let (Some(end), Some(last)) =
                (word.chars().last().filter(|c| ".?!".contains(*c)), kept.last_mut())
            {
                if last.ends_with(',') {
                    last.pop();
                }
                if !last.ends_with(['.', '?', '!']) {
                    last.push(end);
                }
            }
            continue;
        }
        // Compared as written too, so "it. It" across two sentences stays.
        if STUTTERS.contains(&plain.as_str())
            && kept.last().is_some_and(|last| last.eq_ignore_ascii_case(word.trim_end_matches(',')))
        {
            continue;
        }
        kept.push(word.to_owned());
    }
    let mut joined = kept.join(" ");
    if let Some(first) = joined.chars().next().filter(|c| c.is_lowercase()) {
        joined.replace_range(..first.len_utf8(), &first.to_uppercase().to_string());
    }
    joined
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fillers_and_stutters_go() {
        assert_eq!(tidy(" Um, open the the file, uh, please."), "Open the file, please.");
        assert_eq!(tidy("It works, um."), "It works.");
        assert_eq!(tidy("He had had it. It was very very good."), "He had had it. It was very very good.");
        assert_eq!(tidy("uh"), "");
    }

    /// Needs the library and the model. `KARKHANA_TEST_WAV` names 16 kHz mono sound.
    #[test]
    #[ignore = "needs Parakeet and a recording"]
    fn a_loaded_model_answers_again_and_again() {
        let file = std::env::var("KARKHANA_TEST_WAV").unwrap();
        let bytes = std::fs::read(file).unwrap();
        let all = samples(bytes.get(44..).unwrap());
        let start = std::time::Instant::now();
        let threads = std::thread::available_parallelism().map_or(4, |count| count.get());
        let mut one = Parakeet::load(&folder().join("bin"), &model(), (threads / 2).max(2)).unwrap();
        println!("loaded in {:?}", start.elapsed());
        for seconds in [2, 4, 10, 30] {
            let part = all.get(..all.len().min(seconds * 16_000)).unwrap();
            let start = std::time::Instant::now();
            let words = tidy(&one.write_down(part).unwrap());
            println!("{:.1}s of sound in {:?}: {words}", part.len() as f32 / 16_000.0, start.elapsed());
        }
    }
}
