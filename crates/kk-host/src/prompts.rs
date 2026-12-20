//! Saved prompts, and running them at set times. Nothing runs late: a time that passed while the
//! app was closed or the PC slept is reported, and the user decides.

use std::sync::Arc;
use std::time::Duration;

use kk_ipc::{Phase, Prompt, Schedule};
use kk_platform::local_time;
use kk_store::SavedPane;
use serde_json::Value;

use crate::host::{Host, new_id, now_ms};
use crate::session::Command;

const MAX_PROMPTS: usize = 200;
const MAX_TEXT: usize = 100_000;
const MAX_NAME: usize = 100;
/// Each run can use a good part of the user's plan, so it must not come too often.
const LEAST_MINUTES: u32 = 5;
const MINUTE: u64 = 60_000;
const DAY: u64 = 1440;
/// A run this much after its time still counts as being on time.
const LATE: u64 = 2 * MINUTE;

/// When a schedule comes next after `now`. `None` if it never does.
fn next_time(
    schedule: &Schedule,
    now: u64,
    clock: impl Fn(u64) -> Option<(u64, u32)>,
) -> Option<u64> {
    let (at, days) = match schedule {
        Schedule::Every { minutes } => return Some(now + u64::from(*minutes) * MINUTE),
        Schedule::At { minute, days } => (u64::from(*minute), days),
    };
    let whole = now - now % MINUTE;
    let (today, minute) = clock(whole)?;
    let shown = today * DAY + u64::from(minute);
    (today..=today + 8).find_map(|day| {
        // 1970-01-01 was a Thursday.
        if !days.contains(&(((day + 3) % 7) as u8)) {
            return None;
        }
        let wanted = day * DAY + at;
        let guess = (whole + wanted * MINUTE).checked_sub(shown * MINUTE)?;
        // Clocks may change between now and then.
        let (day, minute) = clock(guess)?;
        let there = day * DAY + u64::from(minute);
        let time = (guess + wanted * MINUTE).checked_sub(there * MINUTE)?;
        (time > now).then_some(time)
    })
}

fn next(prompt: &Prompt, now: u64) -> Option<u64> {
    next_time(prompt.schedule.as_ref()?, now, |ms| local_time(ms).ok())
}

impl Host {
    pub fn save_prompt(&self, prompt: Prompt) -> Result<String, String> {
        let name: String = prompt.name.trim().chars().take(MAX_NAME).collect();
        if name.is_empty() || prompt.text.trim().is_empty() {
            return Err("A prompt needs a name and a text.".into());
        }
        if prompt.text.len() > MAX_TEXT {
            return Err("This prompt is too long.".into());
        }
        if let Some(project) = &prompt.project {
            self.project(project)?;
        }
        match &prompt.schedule {
            Some(_) if prompt.project.is_none() => {
                return Err("Choose the project in which it should run.".into());
            }
            Some(Schedule::Every { minutes }) if *minutes < LEAST_MINUTES => {
                return Err(format!("It can run every {LEAST_MINUTES} minutes at most."));
            }
            Some(Schedule::At { minute, days })
                if u64::from(*minute) >= DAY || !days.iter().any(|day| *day < 7) =>
            {
                return Err("Choose a time and at least one day.".into());
            }
            _ => {}
        }
        let id = if prompt.id.is_empty() { new_id() } else { prompt.id.clone() };
        let mut full = false;
        self.edit(|saved| {
            let count = saved.prompts.len();
            let old = saved.prompts.iter_mut().find(|other| other.id == id);
            let session = old.as_ref().and_then(|old| old.session.clone());
            let mut prompt =
                Prompt { id: id.clone(), name, session, missed: None, problem: None, ..prompt };
            prompt.next = next(&prompt, now_ms());
            match old {
                Some(old) => *old = prompt,
                None if count >= MAX_PROMPTS => full = true,
                None => saved.prompts.push(prompt),
            }
        });
        if full { Err(format!("There can be {MAX_PROMPTS} prompts at most.")) } else { Ok(id) }
    }

    pub fn edit_prompt(&self, id: &str, edit: impl FnOnce(&mut Prompt)) -> Result<Value, String> {
        let mut found = false;
        self.edit(|saved| {
            if let Some(prompt) = saved.prompts.iter_mut().find(|prompt| prompt.id == id) {
                found = true;
                edit(prompt);
            }
        });
        found.then_some(Value::Null).ok_or_else(|| "This prompt no longer exists.".into())
    }

    /// Sends a prompt in its project, in a session of its own.
    pub async fn run_prompt(self: &Arc<Self>, id: &str) -> Result<String, String> {
        let prompt = self.board.read(|state| state.prompts.iter().find(|p| p.id == id).cloned());
        let prompt = prompt.ok_or("This prompt no longer exists.")?;
        let project = prompt.project.ok_or("This prompt belongs to no project.")?;
        if !self.project(&project)?.trusted {
            return Err("Trust this folder first.".into());
        }
        let phase = |id: &String| {
            self.board.read(|state| state.sessions.iter().find(|s| s.id == *id).map(|s| s.phase))
        };
        let before = prompt.session.filter(|session| phase(session).is_some());
        if let Some(session) = &before
            && !matches!(phase(session), Some(Phase::Idle | Phase::Asleep | Phase::Crashed))
        {
            return Err("The last run is still working.".into());
        }
        let session = match before {
            Some(session) if prompt.same_session => session,
            before => {
                // Its conversation stays among the saved ones.
                if let Some(old) = before {
                    self.close_session(&old).await;
                }
                let title = prompt.name.clone();
                self.open_pane(SavedPane { project, title, ..SavedPane::default() })
            }
        };
        self.edit_prompt(id, |prompt| {
            prompt.session = Some(session.clone());
            prompt.missed = None;
            prompt.problem = None;
        })?;
        self.tell(&session, Command::Send { text: prompt.text, images: Vec::new() }).await?;
        Ok(session)
    }

    /// Runs prompts when their time comes.
    pub async fn run_prompts(self: Arc<Self>) {
        let mut timer = tokio::time::interval(Duration::from_secs(5));
        // After the PC slept, one look is enough.
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            timer.tick().await;
            let now = now_ms();
            let due: Vec<Prompt> = self.board.read(|state| {
                let due = |prompt: &&Prompt| {
                    prompt.schedule.is_some() && prompt.next.is_none_or(|next| next <= now)
                };
                state.prompts.iter().filter(due).cloned().collect()
            });
            for prompt in due {
                let planned = prompt.next;
                let late = planned.is_none_or(|planned| now - planned > LATE);
                let again = next(&prompt, now);
                let _ = self.edit_prompt(&prompt.id, |prompt| {
                    prompt.next = again;
                    if late {
                        prompt.missed = planned.or(prompt.missed);
                    }
                });
                if late {
                    continue;
                }
                if let Err(problem) = self.run_prompt(&prompt.id).await {
                    let _ = self.edit_prompt(&prompt.id, |prompt| {
                        prompt.missed = planned;
                        prompt.problem = Some(problem);
                    });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A zone two hours ahead of UTC, and three from the evening of day 10 on.
    fn clock(ms: u64) -> Option<(u64, u32)> {
        let minutes = ms / MINUTE;
        let ahead = if minutes >= 10 * DAY + 20 * 60 { 180 } else { 120 };
        let shown = minutes + ahead;
        Some((shown / DAY, (shown % DAY) as u32))
    }

    #[test]
    fn the_next_time_follows_days_and_clock_changes() {
        // Day 10 (1970-01-11) is a Sunday. It is 08:00 there.
        let now = (10 * DAY + 6 * 60) * MINUTE;
        let at = |minute, days: &[u8]| {
            let schedule = Schedule::At { minute, days: days.to_vec() };
            next_time(&schedule, now, clock).and_then(clock)
        };
        let every = [0, 1, 2, 3, 4, 5, 6];
        assert_eq!(at(540, &every), Some((10, 540)), "later today");
        assert_eq!(at(480, &every), Some((11, 480)), "not this very minute");
        assert_eq!(at(420, &every), Some((11, 420)), "tomorrow, with the clock changed");
        assert_eq!(at(420, &[2]), Some((13, 420)), "Wednesday");
        assert_eq!(at(420, &[6]), Some((17, 420)), "a week later");
        assert_eq!(at(420, &[]), None);
        let every = Schedule::Every { minutes: 30 };
        assert_eq!(next_time(&every, now, clock), Some(now + 30 * MINUTE));
    }
}
