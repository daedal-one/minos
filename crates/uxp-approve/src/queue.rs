//! The requests that wait, without any input or output.

use crate::protocol::{FromScreen, Item, Request, Secret, Status, ToCaller, Waiting};
use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

const MAX_PER_USER: usize = 8;
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(300);
const MAX_TIMEOUT: Duration = Duration::from_secs(900);
/// After this many refused or ignored requests within an hour, the user is not notified again
/// until they open the screen themself.
const REFUSALS: usize = 3;
const REFUSAL_WINDOW: Duration = Duration::from_secs(3600);

struct Entry {
    request: Request,
    status: Status,
}

#[derive(Default)]
pub struct Queue {
    next: u64,
    entries: BTreeMap<u64, Entry>,
    refusals: HashMap<u32, Vec<Instant>>,
}

impl Queue {
    /// Adds a request and says how long it may wait.
    pub fn add(&mut self, request: Request) -> Result<(u64, Duration), &'static str> {
        let request = request.cleaned()?;
        if self
            .entries
            .values()
            .filter(|e| e.request.uid == request.uid)
            .count()
            >= MAX_PER_USER
        {
            return Err("too many requests are waiting");
        }
        let timeout = request
            .timeout_s
            .map_or(DEFAULT_TIMEOUT, Duration::from_secs)
            .min(MAX_TIMEOUT);
        self.next += 1;
        self.entries.insert(
            self.next,
            Entry {
                request,
                status: Status::Waiting,
            },
        );
        Ok((self.next, timeout))
    }

    /// The user's reaction, if it fits a request of the user the screen was opened for.
    pub fn react(
        &mut self,
        uid: u32,
        reaction: FromScreen,
        now: Instant,
    ) -> Option<(u64, ToCaller)> {
        let (id, secret) = match reaction {
            FromScreen::Answer { id, secret } => (id, Some(secret)),
            FromScreen::Refuse { id } => (id, None),
            FromScreen::SetPhrase { .. } => return None,
        };
        let entry = self.entries.get_mut(&id).filter(|e| e.request.uid == uid)?;
        let Some(secret) = secret else {
            self.entries.remove(&id);
            self.refusals.entry(uid).or_default().push(now);
            return Some((id, ToCaller::Refused));
        };
        if entry.status == Status::Checking || !acceptable(entry.request.ask, &secret) {
            return None;
        }
        entry.status = Status::Checking;
        Some((id, ToCaller::Answer { secret }))
    }

    pub fn retry(&mut self, id: u64, message: &str) {
        if let Some(e) = self.entries.get_mut(&id) {
            e.status = Status::Wrong {
                message: crate::protocol::clean(message, 160),
            };
        }
    }

    pub fn remove(&mut self, id: u64) -> Option<Request> {
        self.entries.remove(&id).map(|e| e.request)
    }

    pub fn expire(&mut self, id: u64, now: Instant) {
        if let Some(request) = self.remove(id) {
            self.refusals.entry(request.uid).or_default().push(now);
        }
    }

    /// The user opened the screen, so they may be notified again.
    pub fn opened(&mut self, uid: u32) {
        self.refusals.remove(&uid);
    }

    pub fn items(&self, uid: u32) -> Vec<Item> {
        self.entries
            .iter()
            .filter(|(_, e)| e.request.uid == uid)
            .map(|(id, e)| Item {
                id: *id,
                request: e.request.clone(),
                status: e.status.clone(),
            })
            .collect()
    }

    pub fn waiting(&self, uid: u32, phrase_set: bool, now: Instant) -> Waiting {
        let recent = self.refusals.get(&uid).map_or(0, |r| {
            r.iter()
                .filter(|t| now.duration_since(**t) < REFUSAL_WINDOW)
                .count()
        });
        let waiting = if recent >= REFUSALS {
            0
        } else {
            self.items(uid).len()
        };
        Waiting {
            waiting,
            phrase_set,
        }
    }
}

fn acceptable(ask: crate::protocol::Ask, secret: &Secret) -> bool {
    use crate::protocol::Ask;
    let s = secret.expose();
    match ask {
        Ask::Confirm => !s.trim().is_empty(),
        Ask::Pin => !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()),
        Ask::NewPin => s.len() >= 6 && s.bytes().all(|b| b.is_ascii_digit()),
        Ask::Passphrase | Ask::NewPassphrase => !s.is_empty(),
        Ask::Wait => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::Ask;

    fn request(uid: u32, ask: Ask) -> Request {
        Request {
            uid,
            title: "Test".into(),
            details: vec![],
            code: None,
            ask,
            hint: None,
            timeout_s: None,
        }
    }
    fn answer(id: u64, s: &str) -> FromScreen {
        FromScreen::Answer {
            id,
            secret: Secret::new(s.into()),
        }
    }

    #[test]
    fn only_the_shown_user_answers_and_only_once() {
        let mut q = Queue::default();
        let now = Instant::now();
        let (id, _) = q.add(request(1000, Ask::Pin)).unwrap();
        assert!(q.react(1001, answer(id, "123456"), now).is_none());
        assert!(q.react(1001, FromScreen::Refuse { id }, now).is_none());
        assert!(q.react(1000, answer(id, "12a"), now).is_none());
        assert!(q.react(1000, answer(id, "123456"), now).is_some());
        assert!(q.react(1000, answer(id, "123456"), now).is_none());
        q.retry(id, "Wrong PIN");
        assert!(q.react(1000, answer(id, "654321"), now).is_some());
        assert!(q.items(1001).is_empty());
    }

    #[test]
    fn a_click_is_not_an_approval() {
        let mut q = Queue::default();
        let now = Instant::now();
        let (wait, _) = q.add(request(1000, Ask::Wait)).unwrap();
        assert!(q.react(1000, answer(wait, ""), now).is_none());
        let (new, _) = q.add(request(1000, Ask::NewPin)).unwrap();
        assert!(q.react(1000, answer(new, "12345"), now).is_none());
    }

    #[test]
    fn stops_notifying_after_three_refusals() {
        let mut q = Queue::default();
        let now = Instant::now();
        for i in 0..3 {
            let (id, _) = q.add(request(1000, Ask::Pin)).unwrap();
            assert_eq!(q.waiting(1000, true, now).waiting, 1);
            if i == 0 {
                q.expire(id, now)
            } else {
                q.react(1000, FromScreen::Refuse { id }, now).unwrap();
            }
        }
        q.add(request(1000, Ask::Pin)).unwrap();
        assert_eq!(q.waiting(1000, true, now).waiting, 0);
        assert_eq!(q.items(1000).len(), 1);
        assert_eq!(q.waiting(1000, true, now + REFUSAL_WINDOW).waiting, 1);
        q.opened(1000);
        assert_eq!(q.waiting(1000, true, now).waiting, 1);
    }

    #[test]
    fn one_user_cannot_fill_the_queue_for_others() {
        let mut q = Queue::default();
        for _ in 0..MAX_PER_USER {
            q.add(request(1000, Ask::Pin)).unwrap();
        }
        assert!(q.add(request(1000, Ask::Pin)).is_err());
        assert!(q.add(request(1001, Ask::Pin)).is_ok());
    }
}
