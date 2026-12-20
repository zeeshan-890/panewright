//! Windows' own speech recognition, in two forms.
//!
//! Commands: it only knows the given phrases, so it works on this PC alone and nothing is
//! recorded or sent anywhere.
//!
//! Dictation: any words. Windows only does this with its "online speech recognition" switched
//! on, and then it is Microsoft's service that turns the sound into text.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use kk_ipc::{Dictated, DictationEnd};
use windows::Foundation::TypedEventHandler;

use windows::Globalization::Language;
use windows::Media::SpeechRecognition::{
    SpeechContinuousRecognitionCompletedEventArgs,
    SpeechContinuousRecognitionResultGeneratedEventArgs, SpeechContinuousRecognitionSession,
    SpeechRecognitionConfidence, SpeechRecognitionHypothesisGeneratedEventArgs,
    SpeechRecognitionListConstraint, SpeechRecognitionResultStatus, SpeechRecognizer,
};
use windows::core::{Error, HSTRING};
use windows_collections::IIterable;

const MAX_PHRASES: usize = 300;
/// How long to wait for the first word.
const SILENCE: Duration = Duration::from_secs(6);
/// Dictation closes the microphone after this long without words.
const DICTATION_SILENCE: Duration = Duration::from_secs(30);

/// Blocks until something was said or it stayed quiet.
pub fn listen(phrases: &[String]) -> Result<Option<String>, String> {
    let recognizer = prepare(phrases).map_err(explain)?;
    let heard = recognizer.RecognizeAsync().and_then(|work| work.join()).map_err(explain)?;
    let _ = recognizer.Close();
    let status = heard.Status().map_err(explain)?;
    match status {
        SpeechRecognitionResultStatus::Success => {}
        SpeechRecognitionResultStatus::TimeoutExceeded
        | SpeechRecognitionResultStatus::UserCanceled => return Ok(None),
        SpeechRecognitionResultStatus::MicrophoneUnavailable => {
            return Err("The microphone cannot be used. Check it in Windows' privacy settings.".into());
        }
        other => return Err(format!("Windows could not listen (status {}).", other.0)),
    }
    // A guess must not stop or allow anything.
    let sure = [SpeechRecognitionConfidence::High, SpeechRecognitionConfidence::Medium];
    if !heard.Confidence().is_ok_and(|confidence| sure.contains(&confidence)) {
        return Ok(None);
    }
    let text = heard.Text().map_err(explain)?.to_string();
    Ok(Some(text).filter(|text| !text.is_empty()))
}

type Report = Arc<dyn Fn(Dictated) + Send + Sync>;

/// One open microphone that writes down what it hears.
struct Dictation {
    recognizer: SpeechRecognizer,
    session: SpeechContinuousRecognitionSession,
    /// Set when the time limit stops it, so that the end is reported as that.
    limit: Arc<AtomicBool>,
}

impl Dictation {
    fn start(report: Report) -> Result<Self, Error> {
        let recognizer = english()?;
        // Without a list of phrases, any words are understood.
        let ready = recognizer.CompileConstraintsAsync()?.join()?;
        if ready.Status()? != SpeechRecognitionResultStatus::Success {
            return Err(Error::empty());
        }
        let guess = report.clone();
        recognizer.HypothesisGenerated(&TypedEventHandler::<
            SpeechRecognizer,
            SpeechRecognitionHypothesisGeneratedEventArgs,
        >::new(move |_, event| {
            let text = event.ok()?.Hypothesis()?.Text()?.to_string();
            guess(Dictated::Guess { text });
            Ok(())
        }))?;
        let session = recognizer.ContinuousRecognitionSession()?;
        session.SetAutoStopSilenceTimeout(DICTATION_SILENCE.into())?;
        let said = report.clone();
        session.ResultGenerated(&TypedEventHandler::<
            SpeechContinuousRecognitionSession,
            SpeechContinuousRecognitionResultGeneratedEventArgs,
        >::new(move |_, event| {
            let text = event.ok()?.Result()?.Text()?.to_string();
            said(Dictated::Said { text });
            Ok(())
        }))?;
        let limit = Arc::new(AtomicBool::new(false));
        let limited = limit.clone();
        let done = report.clone();
        session.Completed(&TypedEventHandler::<
            SpeechContinuousRecognitionSession,
            SpeechContinuousRecognitionCompletedEventArgs,
        >::new(move |_, event| {
            let status = event.ok()?.Status()?;
            let why = match status {
                _ if limited.load(Ordering::Relaxed) => DictationEnd::Limit,
                SpeechRecognitionResultStatus::Success
                | SpeechRecognitionResultStatus::UserCanceled => DictationEnd::Stopped,
                SpeechRecognitionResultStatus::TimeoutExceeded => DictationEnd::Silence,
                SpeechRecognitionResultStatus::MicrophoneUnavailable => DictationEnd::Microphone,
                SpeechRecognitionResultStatus::NetworkFailure => DictationEnd::Network,
                _ => DictationEnd::Failed,
            };
            let detail = (why == DictationEnd::Failed).then(|| format!("status {}", status.0));
            done(Dictated::Ended { why, detail });
            Ok(())
        }))?;
        session.StartAsync()?.join()?;
        report(Dictated::Listening);
        Ok(Self { recognizer, session, limit })
    }

    /// Lets Windows finish the words it has, then closes the microphone.
    fn stop(self) {
        // Both fail if it has ended by itself already, which is what is wanted.
        let _ = self.session.StopAsync().and_then(|work| work.join());
        let _ = self.recognizer.Close();
    }
}

/// How an error to start dictation is reported.
fn failed(error: &Error) -> Dictated {
    let why = match error.code().0 as u32 {
        // SPERR_WINRT_PRIVACY_STATEMENT_NOT_ACCEPTED
        0x8004_5509 => DictationEnd::Privacy,
        // E_ACCESSDENIED
        0x8007_0005 => DictationEnd::Microphone,
        _ => DictationEnd::Failed,
    };
    let detail = (why == DictationEnd::Failed).then(|| explain(error.clone()));
    Dictated::Ended { why, detail }
}

#[derive(Default)]
struct Held {
    /// Counts starts and stops. A start that is no longer the last one closes itself.
    wanted: u64,
    open: Option<Dictation>,
}

/// There is one microphone, so at most one dictation.
#[derive(Default, Clone)]
pub struct Microphone(Arc<Mutex<Held>>);

impl Microphone {
    fn held(&self) -> MutexGuard<'_, Held> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Blocks while Windows gets ready. Returns the number of this dictation, if it is open.
    pub fn open(&self, report: impl Fn(Dictated) + Send + Sync + 'static) -> Option<u64> {
        let (mine, old) = {
            let mut held = self.held();
            held.wanted += 1;
            (held.wanted, held.open.take())
        };
        if let Some(old) = old {
            old.stop();
        }
        let report: Report = Arc::new(report);
        let one = match Dictation::start(report.clone()) {
            Ok(one) => one,
            Err(error) => {
                report(failed(&error));
                return None;
            }
        };
        let late = {
            let mut held = self.held();
            if held.wanted == mine {
                held.open = Some(one);
                None
            } else {
                Some(one)
            }
        };
        match late {
            Some(one) => {
                one.stop();
                None
            }
            None => Some(mine),
        }
    }

    /// Makes a start that is still under way close itself. Never blocks for long.
    pub fn forget(&self) {
        self.held().wanted += 1;
    }

    pub fn close(&self) {
        let old = {
            let mut held = self.held();
            held.wanted += 1;
            held.open.take()
        };
        if let Some(old) = old {
            old.stop();
        }
    }

    /// Ends the dictation with this number because it has run too long.
    pub fn time_up(&self, number: u64) {
        let old = {
            let mut held = self.held();
            if held.wanted != number {
                return;
            }
            held.open.take()
        };
        if let Some(old) = old {
            old.limit.store(true, Ordering::Relaxed);
            old.stop();
        }
    }
}

/// A recognizer for English. Without English speech in Windows, its usual language must do.
fn english() -> Result<SpeechRecognizer, Error> {
    Language::CreateLanguage(&HSTRING::from("en-US"))
        .and_then(|english| SpeechRecognizer::Create(&english))
        .or_else(|_| SpeechRecognizer::new())
}

fn prepare(phrases: &[String]) -> Result<SpeechRecognizer, Error> {
    let recognizer = english()?;
    let phrases: Vec<HSTRING> = phrases.iter().take(MAX_PHRASES).map(HSTRING::from).collect();
    let list = SpeechRecognitionListConstraint::Create(&IIterable::from(phrases))?;
    recognizer.Constraints()?.Append(&list)?;
    let limits = recognizer.Timeouts()?;
    limits.SetInitialSilenceTimeout(SILENCE.into())?;
    limits.SetBabbleTimeout(SILENCE.into())?;
    let ready = recognizer.CompileConstraintsAsync()?.join()?;
    if ready.Status()? != SpeechRecognitionResultStatus::Success {
        return Err(Error::empty());
    }
    Ok(recognizer)
}

fn explain(error: Error) -> String {
    let text = error.message();
    if text.is_empty() {
        "Windows has no speech recognition for this language.".into()
    } else {
        format!("Windows could not listen: {text}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs the speech parts of Windows, but no microphone.
    #[test]
    #[ignore = "needs English speech in Windows"]
    fn windows_accepts_the_phrases() {
        let phrases = ["what is waiting".to_owned(), "open website".to_owned()];
        assert!(prepare(&phrases).map_err(explain).is_ok_and(|one| one.Close().is_ok()));
    }

    /// Opens the microphone for a moment if Windows allows dictation, and prints what it says.
    #[test]
    #[ignore = "uses the microphone"]
    fn dictation_starts_or_says_why_not() {
        let reports = Arc::new(Mutex::new(Vec::new()));
        let seen = reports.clone();
        let microphone = Microphone::default();
        let number = microphone.open(move |report| {
            seen.lock().unwrap().push(report);
        });
        std::thread::sleep(Duration::from_millis(500));
        microphone.close();
        std::thread::sleep(Duration::from_millis(500));
        let reports = reports.lock().unwrap();
        println!("open: {} reports: {reports:?}", number.is_some());
        assert!(matches!(reports.last(), Some(Dictated::Ended { .. })));
    }
}
