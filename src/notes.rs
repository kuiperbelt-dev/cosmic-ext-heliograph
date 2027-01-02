//! One phone's notifications as the window and the panel popup show them: stacked by app, which
//! entries stand there, and the reply being typed. No widgets.

use crate::files::DOUBLE_CLICK;
use crate::model::Note;
use std::collections::{HashMap, HashSet};
use std::time::Instant;

/// The most apps without "Show all".
pub const FEW: usize = 3;

/// What the person does with the list.
#[derive(Debug, Clone)]
pub enum Act {
    Reply(u64),
    Text(String),
    Send,
    Remove(u64),
    Clear,
    /// Clears what one app has posted.
    ClearApp(String),
    All(bool),
    /// Opens or closes an app's stack.
    Stack(String),
    /// The pointer came onto the list or left it.
    OverList(bool),
    /// The same for what stands below the list.
    OverRest(bool),
}

/// What the daemon is to be asked.
#[derive(Debug, Clone, PartialEq)]
pub enum Call {
    /// The daemon refuses it when the notification is no longer of this title and group.
    Reply {
        number: u64,
        title: String,
        group: String,
        text: String,
    },
    Remove(u64),
    Clear(Vec<u64>),
}

/// The line under a message.
#[derive(Debug, Clone)]
pub struct Reply {
    /// The notification's number; 0 once the daemon that gave it is gone.
    pub number: u64,
    pub text: String,
    pub sending: bool,
    /// Why the reply was not sent, as a sentence.
    pub error: Option<String>,
    /// The heading when the line opened. Under another one the notification is another
    /// conversation, and what was typed is not for it.
    pub title: String,
    pub group: String,
    /// The message as it was when the line opened, which keeps the line where it is.
    pub opened: String,
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub note: Note,
    /// The phone has removed it; it stays while it must not move away.
    pub gone: bool,
    /// How many more its app has, on the first entry of each app; else 0.
    pub rest: usize,
}

#[derive(Debug, Default)]
pub struct Notes {
    /// What the daemon lists, newest first.
    list: Vec<Note>,
    /// What is on screen.
    pub shown: Vec<Entry>,
    pub reply: Option<Reply>,
    pub all: bool,
    /// The apps whose stack is open.
    open: HashSet<String>,
    over_list: bool,
    over_rest: bool,
    /// The pointer has left the window, which the two above do not hear of.
    away: bool,
    /// Something below the list is being typed in.
    typing: bool,
    /// The entry that is the first of its app and has its place among the few, however old it is.
    wanted: Option<u64>,
    /// Replies typed and put aside, by number and heading.
    drafts: HashMap<(u64, String), String>,
    /// What the person removed and the daemon may still list.
    removed: HashSet<u64>,
    /// When the person removed an entry last.
    removed_at: Option<Instant>,
}

impl Notes {
    pub fn arrived(&mut self, mut list: Vec<Note>) {
        self.removed
            .retain(|number| list.iter().any(|n| n.number == *number));
        list.retain(|n| !self.removed.contains(&n.number));
        self.open.retain(|app| list.iter().any(|n| n.app == *app));
        self.list = list;
        if self.list.is_empty() {
            self.all = false;
        }
        self.settle();
    }

    /// The daemon did not remove what it was asked to: the next list shows it again.
    pub fn refused(&mut self) {
        self.removed.clear();
    }

    /// Whether the notification of the open reply line is now about something else.
    pub fn changed(&self, reply: &Reply) -> bool {
        let entry = self.shown.iter().find(|e| e.note.number == reply.number);
        entry.is_some_and(|e| e.note.title != reply.title || e.note.group != reply.group)
    }

    /// Whether there are apps with nothing on screen.
    pub fn more(&self) -> bool {
        self.list
            .iter()
            .any(|n| !self.shown.iter().any(|e| e.note.app == n.app))
    }

    pub fn is_open(&self, app: &str) -> bool {
        self.open.contains(app)
    }

    pub fn app_clearable(&self, app: &str) -> bool {
        self.list.iter().any(|n| n.clearable && n.app == app)
    }

    pub fn clearable(&self) -> bool {
        self.list.iter().any(|n| n.clearable)
    }

    pub fn set_typing(&mut self, typing: bool) {
        if self.typing != typing {
            self.typing = typing;
            self.settle();
        }
    }

    /// The apps with the newest notifications, each with its newest one, or all with its stack open.
    fn newest(&self) -> Vec<Entry> {
        let mut stacks: Vec<Vec<&Note>> = Vec::new();
        for n in &self.list {
            match stacks.iter_mut().find(|s| s[0].app == n.app) {
                Some(stack) => stack.push(n),
                None => stacks.push(vec![n]),
            }
        }
        let wanted = |n: &&Note| Some(n.number) == self.wanted;
        let old = stacks.iter().position(|s| s.iter().any(wanted));
        if let Some(stack) = old.map(|at| &mut stacks[at]) {
            stack.sort_by_key(|n| !wanted(n));
        }
        if !self.all {
            if let Some(at) = old.filter(|at| *at >= FEW) {
                stacks.swap(FEW - 1, at);
            }
            stacks.truncate(FEW);
        }
        let mut entries = Vec::new();
        for stack in stacks {
            let most = if self.is_open(&stack[0].app) {
                stack.len()
            } else {
                1
            };
            for (i, note) in stack.iter().take(most).enumerate() {
                entries.push(Entry {
                    note: (*note).clone(),
                    gone: false,
                    rest: if i == 0 { stack.len() - 1 } else { 0 },
                });
            }
        }
        entries
    }

    /// Opens or closes the stack of `app`, where it is.
    fn turn(&mut self, app: String) {
        let Some(at) = self.shown.iter().position(|e| e.note.app == app) else {
            return;
        };
        let first = self.shown[at].note.number;
        let others = self.list.iter().filter(|n| n.app == app);
        let others: Vec<Entry> = others
            .filter(|n| n.number != first)
            .map(|note| Entry {
                note: note.clone(),
                gone: false,
                rest: 0,
            })
            .collect();
        self.shown
            .retain(|e| e.note.app != app || e.note.number == first);
        self.shown[at].rest = others.len();
        if !self.open.remove(&app) {
            self.shown.splice(at + 1..at + 1, others);
            self.open.insert(app);
        }
    }

    /// Where entries of `before` have left the screen, the next one of the app takes the place
    /// of its first.
    fn mend(&mut self, before: &[Entry]) {
        let mut next: Vec<Entry> = Vec::new();
        for was in before.chunk_by(|a, b| a.note.app == b.note.app) {
            let app = &was[0].note.app;
            let stays = self.shown.iter().filter(|e| e.note.app == *app);
            let mut now: Vec<Entry> = stays.cloned().collect();
            if now.len() < was.len() {
                let of_app = |n: &&Note| n.app == *app;
                if now.is_empty()
                    && was[0].rest > 0
                    && let Some(note) = self.list.iter().find(of_app)
                {
                    now.push(Entry {
                        note: note.clone(),
                        gone: false,
                        rest: 0,
                    });
                }
                if let Some(first) = now.first_mut() {
                    let number = first.note.number;
                    let others = self.list.iter().filter(of_app);
                    first.rest = others.filter(|n| n.number != number).count();
                }
            }
            next.append(&mut now);
        }
        self.shown = next;
    }

    /// Brings the screen up to date. Under the pointer and with a reply open, every entry keeps
    /// its place and new ones wait. While the pointer or typing is below the list, it does not
    /// grow. An empty list holds nothing still, apart from the line being typed in.
    fn settle(&mut self) {
        // With nothing left at all the list is not drawn, and hears of no pointer leaving it.
        if self.shown.is_empty() && self.list.is_empty() {
            self.over_list = false;
        }
        let over = self.over_list && !self.away && !self.shown.is_empty();
        if over || self.reply.is_some() {
            let open = self.reply.as_ref().map(|r| r.number);
            let before = self.shown.clone();
            self.shown.retain_mut(
                |e| match self.list.iter().find(|n| n.number == e.note.number) {
                    Some(n) => {
                        (e.note, e.gone) = (n.clone(), false);
                        true
                    }
                    None => {
                        e.gone = true;
                        over || open == Some(e.note.number)
                    }
                },
            );
            self.mend(&before);
            return;
        }
        let mut next = self.newest();
        let below = self.over_rest && !self.away && !self.shown.is_empty();
        if below || self.typing {
            next.truncate(self.shown.len());
        }
        self.shown = next;
    }

    /// Takes the reply line away and keeps what was typed for the next time.
    pub fn close_reply(&mut self) -> bool {
        let Some(reply) = self.reply.take() else {
            return false;
        };
        if reply.number != 0 && !reply.text.is_empty() {
            self.drafts.insert((reply.number, reply.title), reply.text);
        }
        self.settle();
        true
    }

    /// Opens the reply line of the entry `number`, which must be on screen or wanted.
    fn open_reply(&mut self, number: u64) {
        let open = self.reply.as_ref().filter(|r| r.number == number);
        if open.is_some_and(|r| !self.changed(r)) {
            return;
        }
        self.close_reply();
        let entry = self.shown.iter().find(|e| e.note.number == number);
        let Some(note) = entry.map(|e| e.note.clone()) else {
            return;
        };
        let title = note.title;
        let draft = self.drafts.remove(&(number, title.clone()));
        self.reply = Some(Reply {
            number,
            text: draft.unwrap_or_default(),
            sending: false,
            error: None,
            title,
            group: note.group,
            opened: note.text,
        });
    }

    /// Puts the entry of a clicked popup on screen, with its reply line when it can be answered.
    /// False while it is not in the list.
    pub fn show(&mut self, number: u64) -> bool {
        let Some(n) = self.list.iter().find(|n| n.number == number) else {
            return false;
        };
        let answer = n.can_reply && !n.answered;
        self.open.remove(&n.app);
        self.close_reply();
        // Among all of them it could stand far below what is in view.
        self.all = false;
        self.wanted = Some(number);
        self.shown = self.newest();
        if answer {
            self.open_reply(number);
        }
        true
    }

    pub fn act(&mut self, act: Act) -> Option<Call> {
        match act {
            Act::Reply(number) => self.open_reply(number),
            Act::Text(text) => {
                if let Some(r) = &mut self.reply {
                    (r.text, r.error) = (text, None);
                }
            }
            Act::Send => {
                let r = self.reply.as_ref()?;
                if r.number == 0 || r.sending || r.text.trim().is_empty() || self.changed(r) {
                    return None;
                }
                let r = self.reply.as_mut()?;
                (r.sending, r.error) = (true, None);
                return Some(Call::Reply {
                    number: r.number,
                    title: r.title.clone(),
                    group: r.group.clone(),
                    text: r.text.clone(),
                });
            }
            Act::Remove(number) => {
                if self.clicked_twice() {
                    return None;
                }
                // One the phone has removed already only has to leave the screen.
                let gone = self.shown.iter().any(|e| e.gone && e.note.number == number);
                self.leave(&[number]);
                return (!gone).then_some(Call::Remove(number));
            }
            Act::Clear => return self.clear(|_| true),
            Act::ClearApp(app) => {
                if self.clicked_twice() {
                    return None;
                }
                return self.clear(|n| n.app == app);
            }
            Act::Stack(app) => {
                self.close_reply();
                self.turn(app);
            }
            Act::All(all) => {
                self.all = all;
                self.wanted = None;
                self.close_reply();
                self.shown = self.newest();
            }
            Act::OverList(over) => {
                self.over_list = over;
                self.settle();
            }
            Act::OverRest(over) => {
                self.over_rest = over;
                self.settle();
            }
        }
        None
    }

    /// Whether this removal is the second click of a double one. The next entry has moved up under
    /// the pointer by then, and the click is not meant for it.
    fn clicked_twice(&mut self) -> bool {
        let twice = self.removed_at.is_some_and(|t| t.elapsed() < DOUBLE_CLICK);
        if !twice {
            self.removed_at = Some(Instant::now());
        }
        twice
    }

    fn clear(&mut self, which: impl Fn(&Note) -> bool) -> Option<Call> {
        let goes = |n: &Note| n.clearable && which(n);
        let all = self.list.iter().filter(|n| goes(n));
        let numbers: Vec<u64> = all.map(|n| n.number).collect();
        // Also what the phone removed already and is still on screen.
        let gone = self.shown.iter().filter(|e| e.gone && goes(&e.note));
        let mut leaving = numbers.clone();
        leaving.extend(gone.map(|e| e.note.number));
        self.leave(&leaving);
        (!numbers.is_empty()).then_some(Call::Clear(numbers))
    }

    /// The person's own doing: these entries go at once, also from under the pointer.
    fn leave(&mut self, numbers: &[u64]) {
        let stays = |number: u64| !numbers.contains(&number);
        for n in self.list.iter().filter(|n| !stays(n.number)) {
            self.removed.insert(n.number);
        }
        let before = self.shown.clone();
        self.shown.retain(|e| stays(e.note.number));
        self.list.retain(|n| stays(n.number));
        self.mend(&before);
        self.drafts.retain(|(number, _), _| stays(*number));
        self.reply.take_if(|r| !stays(r.number));
        self.settle();
    }

    /// The daemon's answer for a reply; `error` is its sentence, which comes back when there is
    /// no line to say it under.
    pub fn replied(&mut self, number: u64, error: Option<String>) -> Option<String> {
        match error {
            None => {
                self.drafts.retain(|(n, _), _| *n != number);
                if self.reply.as_ref().is_some_and(|r| r.number == number) {
                    self.reply = None;
                }
                for n in self.list.iter_mut().filter(|n| n.number == number) {
                    n.answered = true;
                }
                for e in self.shown.iter_mut().filter(|e| e.note.number == number) {
                    e.note.answered = true;
                }
                self.settle();
            }
            Some(why) => {
                let Some(r) = self.reply.as_mut().filter(|r| r.number == number) else {
                    return Some(why);
                };
                (r.sending, r.error) = (false, Some(why));
            }
        }
        None
    }

    /// The daemon is gone, and its numbers with it: the next one counts anew. What is typed
    /// stays to be read, and goes nowhere.
    pub fn daemon_lost(&mut self) {
        self.drafts.clear();
        self.removed.clear();
        self.wanted = None;
        self.reply.take_if(|r| r.text.is_empty());
        if let Some(r) = &mut self.reply {
            self.shown.retain(|e| e.note.number == r.number);
            for e in &mut self.shown {
                (e.note.number, e.gone, e.rest) = (0, true, 0);
            }
            (r.number, r.sending) = (0, false);
        } else {
            self.shown.clear();
        }
        self.list.clear();
    }

    /// The pointer left the window, or came back.
    pub fn set_away(&mut self, away: bool) {
        if self.away != away {
            self.away = away;
            self.settle();
        }
    }

    /// The list is not on screen, so nothing is under the pointer.
    pub fn unwatched(&mut self) {
        if self.over_list || self.over_rest {
            (self.over_list, self.over_rest) = (false, false);
            self.settle();
        }
    }

    /// The popup has closed.
    pub fn left(&mut self) {
        (self.over_list, self.over_rest) = (false, false);
        self.open.clear();
        self.close_reply();
        self.settle();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(number: u64) -> Note {
        Note {
            number,
            app: format!("Chat {number}"),
            title: "Alex".into(),
            group: String::new(),
            text: "Hello".into(),
            time_ms: 0,
            clearable: true,
            can_reply: true,
            answered: false,
            icon: String::new(),
        }
    }

    fn shown(notes: &Notes) -> Vec<u64> {
        notes.shown.iter().map(|e| e.note.number).collect()
    }

    /// Other people's messages stay in sight, and typed words are not thrown away.
    #[test]
    fn the_cross_and_the_pointer_hide_no_message_and_lose_no_reply() {
        let mut notes = Notes::default();
        notes.arrived(vec![note(2), note(1)]);
        notes.act(Act::OverList(true));
        notes.act(Act::Reply(2));
        notes.act(Act::Text("on my way".into()));
        // The phone removes the other one, and its cross is pressed.
        notes.arrived(vec![note(2)]);
        assert_eq!(notes.act(Act::Remove(1)), None);
        assert_eq!(notes.reply.as_ref().map(|r| &*r.text), Some("on my way"));
        assert_eq!(shown(&notes), [2]);

        // A double click on a cross removes one.
        let mut notes = Notes::default();
        notes.arrived(vec![note(2), note(1)]);
        notes.act(Act::OverList(true));
        assert_eq!(notes.act(Act::Remove(2)), Some(Call::Remove(2)));
        assert_eq!(notes.act(Act::Remove(1)), None);
        assert_eq!(shown(&notes), [1]);

        // With the only one cleared, the next ones are listed.
        std::thread::sleep(DOUBLE_CLICK);
        assert_eq!(notes.act(Act::Remove(1)), Some(Call::Remove(1)));
        notes.arrived(vec![note(3)]);
        assert_eq!(shown(&notes), [3]);

        // In a stack, the cross of the first brings up the next, which was not in sight.
        let of_one_app = |number| Note {
            app: "Chat".into(),
            ..note(number)
        };
        let mut notes = Notes::default();
        notes.arrived(vec![of_one_app(3), note(9), of_one_app(2), of_one_app(1)]);
        assert_eq!(shown(&notes), [3, 9]);
        notes.act(Act::OverList(true));
        assert_eq!(notes.act(Act::Remove(3)), Some(Call::Remove(3)));
        assert_eq!(shown(&notes), [2, 9]);
        assert_eq!(notes.shown[0].rest, 1);
        notes.act(Act::Stack("Chat".into()));
        assert_eq!(shown(&notes), [2, 1, 9]);
        std::thread::sleep(DOUBLE_CLICK);
        // The phone removes one, and the app's own button clears the other, not the other app's.
        notes.arrived(vec![note(9), of_one_app(1)]);
        let clear = notes.act(Act::ClearApp("Chat".into()));
        assert_eq!(clear, Some(Call::Clear(vec![1])));
        assert_eq!(shown(&notes), [9]);
    }
}
