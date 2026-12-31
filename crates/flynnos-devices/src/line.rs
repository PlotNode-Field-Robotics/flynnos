//! The waiting line for device commands (FT-2016).
//!
//! Many callers at once used to mean many SSH connections at once, until the
//! device or this box refused some. Now only a few commands are sent to one
//! device at a time and the rest wait their turn, in memory, with a bounded
//! length. A place is held only while this box's SSH call runs: a command
//! that goes on as a job on the device (after its `wait_s`) has freed it.
//!
//! - In order within a session; the sessions take turns, so one cannot
//!   starve another.
//! - A caller that stops waiting loses nothing: the command is started when
//!   its turn comes, on a thread of the line.
//! - Looking at a job ([`Line::look`]) never waits in the line.
//! - When the service stops, [`Line::close`] hands every waiting command
//!   back to be written down as never sent.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};

/// How many commands are sent to one device at once, unless the setting says.
pub const AT_ONCE_DEFAULT: usize = 2;
/// The most the setting may say.
pub const AT_ONCE_MAX: usize = 4;
/// How many commands are sent at once, to all devices together.
pub const TOTAL_AT_ONCE: usize = 6;
/// How many commands may wait for one device.
pub const QUEUE_PER_DEVICE: usize = 64;
/// How many commands may wait in all (each at most
/// [`crate::reach::MAX_COMMAND`] bytes, so about 8 MB at the worst).
pub const QUEUE_TOTAL: usize = 128;
/// How many of one device's places in line one session may take.
pub const QUEUE_PER_SESSION: usize = 48;
/// How many looks at jobs go to one device at once.
pub const LOOKS_PER_DEVICE: usize = 2;
/// How many looks at jobs go out at once, to all devices together.
pub const LOOKS_TOTAL: usize = 4;
/// When a caller that found the line full may try again, in seconds.
pub const RETRY_S: u32 = 30;
/// Sessions whose last turn is remembered before the idle ones are dropped.
const SERVED_MAX: usize = 256;

/// Why a waiting command is called.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Turn {
    /// Send it now.
    Go,
    /// The service is stopping: send nothing, write that down.
    Stopping,
}

/// A waiting command. It runs on a thread of the line, never on the caller's.
pub type Work = Box<dyn FnOnce(Turn) + Send>;

/// The line took no more, in plain words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Full(pub String);

/// What [`Line::cancel`] found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cancel {
    /// It was waiting and is gone: it will never be sent.
    Removed,
    /// It is not waiting.
    NotWaiting,
}

struct Waiting {
    ticket: u64,
    device: String,
    session: String,
    /// The job number and what sends it; `None` while the job is being
    /// written down (the place in line is held already).
    ready: Option<(u64, Work)>,
}

#[derive(Default)]
struct State {
    running: BTreeMap<String, usize>,
    total: usize,
    waiting: Vec<Waiting>,
    /// Session -> the turn it last had.
    served: BTreeMap<String, u64>,
    clock: u64,
    /// Jobs whose SSH call runs now.
    sending: Vec<u64>,
    looks: BTreeMap<String, usize>,
    looking: usize,
    closed: bool,
    tickets: u64,
}

impl State {
    fn runs(&self, device: &str) -> usize {
        self.running.get(device).copied().unwrap_or(0)
    }

    fn take_place(&mut self, device: &str, session: &str) {
        *self.running.entry(device.to_owned()).or_default() += 1;
        self.total += 1;
        self.clock += 1;
        if self.served.len() >= SERVED_MAX {
            let waiting = &self.waiting;
            self.served
                .retain(|s, _| waiting.iter().any(|w| w.session == *s));
        }
        self.served.insert(session.to_owned(), self.clock);
    }

    fn free_place(&mut self, device: &str) {
        self.total -= 1;
        if let Some(n) = self.running.get_mut(device) {
            *n -= 1;
            if *n == 0 {
                self.running.remove(device);
            }
        }
    }

    /// The next to send: the session that had its turn longest ago, and of
    /// its commands the oldest.
    fn next(&self, at_once: usize) -> Option<usize> {
        if self.total >= TOTAL_AT_ONCE {
            return None;
        }
        self.waiting
            .iter()
            .enumerate()
            .filter(|(_, w)| w.ready.is_some() && self.runs(&w.device) < at_once)
            .min_by_key(|(_, w)| (self.served.get(&w.session).copied().unwrap_or(0), w.ticket))
            .map(|(i, _)| i)
    }
}

/// The line. One per [`crate::reach::Reach`].
pub struct Line {
    at_once: usize,
    state: Mutex<State>,
}

/// A place among the running; dropping it lets the next one go.
pub struct Place {
    line: Arc<Line>,
    device: String,
    job: Option<u64>,
}

impl Place {
    /// The job this place sends.
    pub fn job(&mut self, no: u64) {
        self.job = Some(no);
        self.line.lock().sending.push(no);
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        {
            let mut s = self.line.lock();
            s.free_place(&self.device);
            if let Some(no) = self.job {
                s.sending.retain(|j| *j != no);
            }
        }
        self.line.pump();
    }
}

/// A place in line that has no command yet; dropping it gives it up.
pub struct Spot {
    line: Arc<Line>,
    ticket: u64,
}

impl Spot {
    /// Put job `no` in this place. `work` is called once: when its turn
    /// comes, or when the line closes.
    pub fn submit(self, no: u64, work: Work) {
        let refused = {
            let mut s = self.line.lock();
            match s.waiting.iter_mut().find(|w| w.ticket == self.ticket) {
                Some(w) => {
                    w.ready = Some((no, work));
                    None
                }
                // the line closed in between
                None => Some(work),
            }
        };
        if let Some(work) = refused {
            work(Turn::Stopping);
        }
        self.line.pump();
    }
}

impl Drop for Spot {
    fn drop(&mut self) {
        self.line
            .lock()
            .waiting
            .retain(|w| w.ticket != self.ticket || w.ready.is_some());
    }
}

/// What a new command got.
pub enum Entrance {
    /// Send it now, on this thread.
    Now(Place),
    /// It waits its turn.
    Wait(Spot),
}

/// A look at a job that is on its way; dropping it ends it.
pub struct Look {
    line: Arc<Line>,
    device: String,
}

impl Drop for Look {
    fn drop(&mut self) {
        let mut s = self.line.lock();
        s.looking -= 1;
        if let Some(n) = s.looks.get_mut(&self.device) {
            *n -= 1;
            if *n == 0 {
                s.looks.remove(&self.device);
            }
        }
    }
}

/// Gives a running place back however the command ends, a panic included.
struct Running {
    line: Arc<Line>,
    device: String,
    job: u64,
}

impl Drop for Running {
    fn drop(&mut self) {
        drop(Place {
            line: Arc::clone(&self.line),
            device: std::mem::take(&mut self.device),
            job: Some(self.job),
        });
    }
}

impl Line {
    /// A line that sends `at_once` commands to one device at a time (1 to
    /// [`AT_ONCE_MAX`]; anything else is brought inside).
    pub fn new(at_once: usize) -> Arc<Line> {
        Arc::new(Line {
            at_once: at_once.clamp(1, AT_ONCE_MAX),
            state: Mutex::default(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A new command of `session` for `device`: send it now, or wait, or be
    /// told the line is full.
    pub fn enter(self: &Arc<Self>, device: &str, session: &str) -> Result<Entrance, Full> {
        self.pump();
        let mut s = self.lock();
        if s.closed {
            return Err(Full(format!(
                "FlynnOS is stopping, so nothing was recorded or sent; try again in {RETRY_S} seconds"
            )));
        }
        let here = s.waiting.iter().filter(|w| w.device == device).count();
        if here == 0 && s.runs(device) < self.at_once && s.total < TOTAL_AT_ONCE {
            s.take_place(device, session);
            return Ok(Entrance::Now(Place {
                line: Arc::clone(self),
                device: device.to_owned(),
                job: None,
            }));
        }
        let own = s
            .waiting
            .iter()
            .filter(|w| w.device == device && w.session == session)
            .count();
        let why = if own >= QUEUE_PER_SESSION {
            Some(format!(
                "this session has {own} commands waiting for {device} already"
            ))
        } else if here >= QUEUE_PER_DEVICE {
            Some(format!("the line for {device} is full ({here} waiting)"))
        } else if s.waiting.len() >= QUEUE_TOTAL {
            Some(format!(
                "the line for device commands is full ({} waiting)",
                s.waiting.len()
            ))
        } else {
            None
        };
        if let Some(why) = why {
            return Err(Full(format!(
                "{why}, so nothing was recorded or sent; try again in {RETRY_S} seconds"
            )));
        }
        s.tickets += 1;
        let ticket = s.tickets;
        s.waiting.push(Waiting {
            ticket,
            device: device.to_owned(),
            session: session.to_owned(),
            ready: None,
        });
        Ok(Entrance::Wait(Spot {
            line: Arc::clone(self),
            ticket,
        }))
    }

    /// Start as many waiting commands as there are places for.
    pub fn pump(self: &Arc<Self>) {
        loop {
            let mut s = self.lock();
            let Some(i) = s.next(self.at_once) else {
                return;
            };
            let w = s.waiting.remove(i);
            let Some((job, work)) = w.ready else {
                return;
            };
            s.take_place(&w.device, &w.session);
            s.sending.push(job);
            drop(s);
            // kept outside the thread until it runs: a thread that cannot
            // start (the task limit) must not lose the command
            let held = Arc::new(Mutex::new(Some(work)));
            let (theirs, line, device) = (Arc::clone(&held), Arc::clone(self), w.device.clone());
            let started = std::thread::Builder::new()
                .name("device-line".into())
                .spawn(move || {
                    let _running = Running { line, device, job };
                    let work = theirs.lock().unwrap_or_else(|e| e.into_inner()).take();
                    if let Some(work) = work {
                        work(Turn::Go);
                    }
                });
            if started.is_err() {
                // back in its old turn; the next call or look tries again
                let work = held.lock().unwrap_or_else(|e| e.into_inner()).take();
                let mut s = self.lock();
                s.free_place(&w.device);
                s.sending.retain(|j| *j != job);
                // closed meanwhile: it must not go back and be sent later
                if s.closed {
                    drop(s);
                    if let Some(work) = work {
                        work(Turn::Stopping);
                    }
                } else if let Some(work) = work {
                    let at = s.waiting.partition_point(|o| o.ticket < w.ticket);
                    s.waiting.insert(
                        at,
                        Waiting {
                            ready: Some((job, work)),
                            ..w
                        },
                    );
                }
                return;
            }
        }
    }

    /// The place of job `no` in the line of its device, 1 being next; `None`
    /// when it is not waiting.
    pub fn place(&self, no: u64) -> Option<usize> {
        let s = self.lock();
        let of = |w: &Waiting| w.ready.as_ref().map(|(j, _)| *j);
        let device = &s.waiting.iter().find(|w| of(w) == Some(no))?.device;
        let mut left: Vec<&Waiting> = s.waiting.iter().filter(|w| w.device == *device).collect();
        let mut served = s.served.clone();
        let (mut clock, mut place) = (s.clock, 0);
        // the turns as they will be taken
        while !left.is_empty() {
            let (i, _) = left
                .iter()
                .enumerate()
                .min_by_key(|(_, w)| (served.get(&w.session).copied().unwrap_or(0), w.ticket))?;
            let w = left.remove(i);
            place += 1;
            if of(w) == Some(no) {
                return Some(place);
            }
            clock += 1;
            served.insert(w.session.clone(), clock);
        }
        None
    }

    /// Is job `no` being sent right now?
    pub fn sending(&self, no: u64) -> bool {
        self.lock().sending.contains(&no)
    }

    /// Is any job being sent, or picked to be?
    pub fn busy(&self) -> bool {
        !self.lock().sending.is_empty()
    }

    /// Take job `no` out of the line. Its work is dropped, not called.
    pub fn cancel(&self, no: u64) -> Cancel {
        let gone = {
            let mut s = self.lock();
            s.waiting
                .iter()
                .position(|w| w.ready.as_ref().is_some_and(|(j, _)| *j == no))
                .map(|i| s.waiting.remove(i))
        };
        match gone {
            Some(_) => Cancel::Removed,
            None => Cancel::NotWaiting,
        }
    }

    /// A look at a job on `device`. Never waits: `None` when enough looks are
    /// on their way there already.
    pub fn look(self: &Arc<Self>, device: &str) -> Option<Look> {
        self.pump();
        let mut s = self.lock();
        let here = s.looks.get(device).copied().unwrap_or(0);
        if here >= LOOKS_PER_DEVICE || s.looking >= LOOKS_TOTAL {
            return None;
        }
        s.looks.insert(device.to_owned(), here + 1);
        s.looking += 1;
        Some(Look {
            line: Arc::clone(self),
            device: device.to_owned(),
        })
    }

    /// Take no more, and call every waiting command with [`Turn::Stopping`],
    /// on this thread. What runs already goes on.
    pub fn close(&self) {
        let waiting = {
            let mut s = self.lock();
            s.closed = true;
            std::mem::take(&mut s.waiting)
        };
        for (_, work) in waiting.into_iter().filter_map(|w| w.ready) {
            work(Turn::Stopping);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    const LONG: Duration = Duration::from_secs(30);

    /// Commands that say they started, then wait until the test lets one go.
    struct Rig {
        line: Arc<Line>,
        started: mpsc::Receiver<(u64, Turn)>,
        tell: mpsc::Sender<(u64, Turn)>,
        go: mpsc::Sender<()>,
        gate: Arc<Mutex<mpsc::Receiver<()>>>,
        held: Vec<Place>,
    }

    fn rig(at_once: usize) -> Rig {
        let (tell, started) = mpsc::channel();
        let (go, gate) = mpsc::channel();
        Rig {
            line: Line::new(at_once),
            started,
            tell,
            go,
            gate: Arc::new(Mutex::new(gate)),
            held: Vec::new(),
        }
    }

    impl Rig {
        fn work(&self, no: u64) -> Work {
            let (tell, gate) = (self.tell.clone(), Arc::clone(&self.gate));
            Box::new(move |turn| {
                let _ = tell.send((no, turn));
                if turn == Turn::Go {
                    let _ = gate.lock().unwrap().recv_timeout(LONG);
                }
            })
        }

        /// Take a place on `device`, held until the test drops it.
        fn hold(&mut self, device: &str, session: &str) {
            match self.line.enter(device, session).unwrap() {
                Entrance::Now(p) => self.held.push(p),
                Entrance::Wait(_) => panic!("no place"),
            }
        }

        fn queue(&self, device: &str, session: &str, no: u64) {
            match self.line.enter(device, session).unwrap() {
                Entrance::Wait(s) => s.submit(no, self.work(no)),
                Entrance::Now(_) => panic!("{no} did not wait"),
            }
        }

        fn next(&self) -> u64 {
            self.started.recv_timeout(LONG).unwrap().0
        }

        /// Let every command end; their numbers in the order they started.
        fn drain(&mut self, n: usize) -> Vec<u64> {
            (0..n)
                .map(|_| {
                    let no = self.next();
                    self.go.send(()).unwrap();
                    no
                })
                .collect()
        }
    }

    #[test]
    fn ft2016_a_burst_of_50_runs_a_few_at_once_and_all_in_order() {
        let mut r = rig(2);
        r.hold("DV-1", "a");
        r.hold("DV-1", "a");
        for no in 1..=48 {
            r.queue("DV-1", "a", no);
        }
        assert_eq!(r.line.place(1), Some(1));
        assert_eq!(r.line.place(48), Some(48));
        assert!(r.started.try_recv().is_err(), "both places are taken");
        // one place comes free: one command at a time, so in order
        r.held.pop();
        let got = r.drain(48);
        assert_eq!(got, (1..=48).collect::<Vec<_>>());
        assert_eq!(r.line.place(48), None);
    }

    #[test]
    fn ft2016_no_more_than_the_setting_run_at_once() {
        let mut r = rig(2);
        r.hold("DV-1", "a");
        r.hold("DV-1", "a");
        for no in 1..=5 {
            r.queue("DV-1", "a", no);
        }
        r.held.clear();
        let mut first = [r.next(), r.next()];
        first.sort_unstable();
        assert_eq!(first, [1, 2]);
        assert!(
            r.started.recv_timeout(Duration::from_millis(200)).is_err(),
            "a third started"
        );
        assert!(r.line.sending(1) && !r.line.sending(3));
        for _ in 0..5 {
            r.go.send(()).unwrap();
        }
        let mut rest = [r.next(), r.next(), r.next()];
        rest.sort_unstable();
        assert_eq!(rest, [3, 4, 5]);
        // out of range is brought inside
        assert_eq!(Line::new(0).at_once, 1);
        assert_eq!(Line::new(99).at_once, AT_ONCE_MAX);
    }

    #[test]
    fn ft2016_sessions_take_turns() {
        let mut r = rig(1);
        r.hold("DV-1", "a");
        for no in 1..=4 {
            r.queue("DV-1", "a", no);
        }
        r.queue("DV-1", "b", 11);
        r.queue("DV-1", "c", 21);
        assert_eq!((r.line.place(11), r.line.place(21)), (Some(1), Some(2)));
        assert_eq!(r.line.place(1), Some(3));
        r.held.pop();
        assert_eq!(r.drain(6), [11, 21, 1, 2, 3, 4]);
    }

    #[test]
    fn ft2016_a_full_line_says_so_and_one_session_cannot_fill_it() {
        let mut r = rig(1);
        r.hold("DV-1", "a");
        for no in 0..QUEUE_PER_SESSION as u64 {
            r.queue("DV-1", "a", no);
        }
        let full = |r: &Rig, d: &str, s: &str| match r.line.enter(d, s) {
            Err(Full(m)) => m,
            Ok(_) => panic!("{d} {s} got in"),
        };
        let m = full(&r, "DV-1", "a");
        assert!(
            m.contains("this session") && m.contains("try again in 30"),
            "{m}"
        );
        for no in 0..(QUEUE_PER_DEVICE - QUEUE_PER_SESSION) as u64 {
            r.queue("DV-1", "b", 100 + no);
        }
        assert!(full(&r, "DV-1", "c").contains("line for DV-1 is full"));
        // another device has its own places
        r.hold("DV-2", "a");
        r.line.close();
        assert!(full(&r, "DV-3", "a").contains("stopping"));
    }

    #[test]
    fn ft2016_a_cancelled_command_never_runs_and_a_closed_line_reports_the_rest() {
        let mut r = rig(1);
        r.hold("DV-1", "a");
        r.queue("DV-1", "a", 1);
        r.queue("DV-1", "a", 2);
        r.queue("DV-1", "a", 3);
        assert_eq!(r.line.cancel(2), Cancel::Removed);
        assert_eq!(r.line.cancel(2), Cancel::NotWaiting);
        r.line.close();
        let told: Vec<_> = r.started.try_iter().collect();
        assert_eq!(told, [(1, Turn::Stopping), (3, Turn::Stopping)]);
        r.held.clear();
        assert!(r.started.try_recv().is_err(), "nothing was sent");
    }

    #[test]
    fn ft2016_a_look_never_waits_and_is_capped() {
        let mut r = rig(1);
        r.hold("DV-1", "a");
        r.queue("DV-1", "a", 1);
        // commands waiting do not stop a look
        let a = r.line.look("DV-1").unwrap();
        let b = r.line.look("DV-1").unwrap();
        assert!(r.line.look("DV-1").is_none());
        let c = r.line.look("DV-2").unwrap();
        let d = r.line.look("DV-2").unwrap();
        assert!(r.line.look("DV-3").is_none(), "all together");
        drop((a, b, c, d));
        assert!(r.line.look("DV-1").is_some());
        // a place given up leaves no trace
        drop(r.line.enter("DV-1", "a").unwrap());
        assert_eq!(r.line.place(1), Some(1));
        r.line.close();
    }
}
