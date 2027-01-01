//! The events on their way from the connection's thread to the game thread, in order,
//! and how much of them is waiting.
//!
//! What waits is weighed: the bytes of its packets (after decompression), about what
//! they are read into besides (`Reader::taken`: an empty slot of an inventory is one byte
//! sent and eighty here), and for each packet what its event takes, so that many small
//! ones count too. Once [`Limits::waiting`] waits, the connection reads no more, and the
//! server is held back by TCP, until the game thread has taken half of it. An event is
//! never refused or split: what is being handled when the limit is reached still goes in,
//! so the last event does too.
//!
//! The weight is an estimate. Lists grow by doubling, so what waits can take up to about
//! twice as much memory (`tests/taken.rs` of the protocol crate measures it).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, TryRecvError};

use tokio::sync::Notify;

use super::Event;

/// What a packet weighs besides its bytes and what they are read into.
pub(super) const PACKET: usize = size_of::<Event>();

const MIB: usize = 1 << 20;

/// How much the connection holds for the game thread.
#[derive(Debug, Clone, Copy)]
pub(super) struct Limits {
    /// The weight that stops the reading.
    pub waiting: usize,
    /// The most one bundle may weigh. It has to be whole before the game thread can take
    /// any of it, so holding the server back would not help.
    pub bundle: usize,
}

impl Default for Limits {
    /// Far more than play ever has waiting, as keep-alives are not read either while the
    /// server is held back: some minutes of a crowded server, or every chunk of the
    /// largest view distance, for a game thread that gets no frames meanwhile.
    fn default() -> Limits {
        Limits {
            waiting: 512 * MIB,
            bundle: 64 * MIB,
        }
    }
}

#[derive(Debug)]
struct Waiting {
    weight: AtomicUsize,
    limit: usize,
    /// The connection has stopped reading and waits for [`Waiting::room`].
    held: AtomicBool,
    room: Notify,
}

impl Waiting {
    fn has_room(&self) -> bool {
        self.weight.load(Ordering::SeqCst) <= self.limit / 2
    }
}

/// The connection's end.
pub(super) struct EventSender {
    events: mpsc::Sender<(usize, Event)>,
    waiting: Arc<Waiting>,
}

/// The game thread's end.
#[derive(Debug)]
pub struct Events {
    events: mpsc::Receiver<(usize, Event)>,
    waiting: Arc<Waiting>,
}

pub(super) fn channel(limits: Limits) -> (EventSender, Events) {
    let (tx, rx) = mpsc::channel();
    let waiting = Arc::new(Waiting {
        weight: AtomicUsize::new(0),
        limit: limits.waiting,
        held: AtomicBool::new(false),
        room: Notify::new(),
    });
    (
        EventSender {
            events: tx,
            waiting: waiting.clone(),
        },
        Events {
            events: rx,
            waiting,
        },
    )
}

impl EventSender {
    /// Hands on an event of packets that weigh `bytes`, apart from [`PACKET`]. It always
    /// goes in.
    pub fn send(&self, event: Event, bytes: usize) {
        let weight = PACKET + bytes;
        self.waiting.weight.fetch_add(weight, Ordering::SeqCst);
        let _ = self.events.send((weight, event));
    }

    /// Whether the game thread is so far behind that nothing more may be read: from the
    /// limit on, until half of it is taken.
    pub fn held(&self) -> bool {
        let w = &self.waiting;
        if !w.held.load(Ordering::SeqCst) {
            if w.weight.load(Ordering::SeqCst) < w.limit {
                return false;
            }
            w.held.store(true, Ordering::SeqCst);
        }
        // Looked at once `held` is set: whatever is taken after this sees it and wakes the
        // connection.
        let held = !w.has_room();
        w.held.store(held, Ordering::SeqCst);
        held
    }

    /// Waits until [`EventSender::held`] may have changed.
    pub async fn room(&self) {
        self.waiting.room.notified().await;
    }
}

/// What the game thread may still take in one frame.
#[derive(Debug)]
pub struct Budget(usize);

impl Budget {
    /// The weight a frame may take: over two hundred thousand small packets or hundreds of
    /// chunks, which no frame finds waiting but after a long stall. A server that sends
    /// without end still lets every frame come to its end.
    pub const FRAME: usize = 64 * MIB;

    /// A new frame's.
    pub fn frame() -> Budget {
        Budget(Budget::FRAME)
    }
}

impl Events {
    fn taken(&self, (weight, event): (usize, Event)) -> Event {
        let w = &self.waiting;
        w.weight.fetch_sub(weight, Ordering::SeqCst);
        if w.held.load(Ordering::SeqCst) && w.has_room() {
            w.room.notify_one();
        }
        event
    }

    /// The next event, whole even when it weighs more than the budget has left; once that
    /// is used up, [`TryRecvError::Empty`], and the rest stays for the next frame.
    pub fn take(&self, budget: &mut Budget) -> Result<Event, TryRecvError> {
        if budget.0 == 0 {
            return Err(TryRecvError::Empty);
        }
        let next = self.events.try_recv()?;
        budget.0 = budget.0.saturating_sub(next.0);
        Ok(self.taken(next))
    }
}

#[cfg(test)]
impl Events {
    pub(super) fn recv_timeout(
        &self,
        time: std::time::Duration,
    ) -> Result<Event, mpsc::RecvTimeoutError> {
        Ok(self.taken(self.events.recv_timeout(time)?))
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = Event> + '_ {
        self.events.iter().map(|e| self.taken(e))
    }

    /// The weight that waits, and whether the connection has stopped reading for it.
    pub(super) fn waiting(&self) -> (usize, bool) {
        let w = &self.waiting;
        let held = w.held.load(Ordering::SeqCst);
        (w.weight.load(Ordering::SeqCst), held)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruthenium_protocol::packets::{Common, play};

    fn ping(id: i32) -> play::Clientbound {
        play::Clientbound::Common(Common::Ping { id })
    }

    #[test]
    fn a_frame_takes_its_budget_and_leaves_the_rest() {
        let (tx, rx) = channel(Limits::default());
        for (id, bytes) in [(1, 10), (2, Budget::FRAME), (3, 10)] {
            tx.send(Event::Bundle(vec![ping(id), ping(id)]), bytes);
        }
        let frame = || {
            let mut budget = Budget::frame();
            std::iter::from_fn(|| rx.take(&mut budget).ok()).collect::<Vec<_>>()
        };
        let bundle = |id| Event::Bundle(vec![ping(id), ping(id)]);
        // The second is more than is left, and comes whole.
        assert_eq!(frame(), [bundle(1), bundle(2)]);
        assert_eq!(frame(), [bundle(3)]);
        assert_eq!(rx.waiting(), (0, false));
    }

    /// What holds no more than a few events counts each of them, however few bytes it is.
    #[test]
    fn the_connection_is_held_until_half_is_taken() {
        let (tx, rx) = channel(Limits {
            waiting: 4 * PACKET,
            bundle: PACKET,
        });
        let take = || rx.take(&mut Budget::frame()).unwrap();
        for id in 0..3 {
            tx.send(Event::Play(ping(id)), 0);
            assert!(!tx.held());
        }
        tx.send(Event::Play(ping(3)), 0);
        assert!(tx.held());
        assert_eq!(take(), Event::Play(ping(0)));
        assert!(tx.held());
        assert_eq!(take(), Event::Play(ping(1)));
        assert!(!tx.held());
        tx.send(Event::Play(ping(4)), 0);
        assert!(!tx.held());
    }
}
