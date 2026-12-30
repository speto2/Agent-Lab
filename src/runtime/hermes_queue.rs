use chrono::{DateTime, TimeDelta, Utc};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::watch;

const MAX_OVERTAKEN: u32 = 3;
const MAX_PATIENCE: Duration = Duration::from_secs(600);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Turn {
    Waiting(QueuePlace),
    Now,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct QueuePlace {
    pub(crate) number: usize,
    pub(crate) held_until: Option<DateTime<Utc>>,
}

#[derive(Clone)]
struct Waiter {
    id: u64,
    model: String,
    since: Instant,
    overtaken: u32,
    turn: Arc<watch::Sender<Turn>>,
}

fn take_next(waiting: &mut Vec<Waiter>, last_model: Option<&str>, now: Instant) -> Option<Waiter> {
    let front = waiting.first()?;
    let can_be_overtaken = front.overtaken < MAX_OVERTAKEN
        && now.saturating_duration_since(front.since) < MAX_PATIENCE;
    let next = waiting
        .iter()
        .position(|w| can_be_overtaken && Some(w.model.as_str()) == last_model)
        .unwrap_or(0);
    for overtaken in &mut waiting[..next] {
        overtaken.overtaken += 1;
    }
    Some(waiting.remove(next))
}

#[derive(Default)]
struct Line {
    last_id: u64,
    running: Option<u64>,
    held_until: Option<DateTime<Utc>>,
    last_model: Option<String>,
    waiting: Vec<Waiter>,
}

impl Line {
    fn free(&mut self) {
        self.running = None;
        self.held_until = None;
    }

    fn advance(&mut self, now: Instant) {
        if self.running.is_none() {
            if let Some(next) = take_next(&mut self.waiting, self.last_model.as_deref(), now) {
                self.running = Some(next.id);
                self.last_model = Some(next.model);
                next.turn.send_replace(Turn::Now);
            }
        }
        self.tell_places(now);
    }

    fn tell_places(&self, now: Instant) {
        let mut waiting = self.waiting.clone();
        let mut last_model = self.last_model.clone();
        let mut number = 0;
        while let Some(next) = take_next(&mut waiting, last_model.as_deref(), now) {
            number += 1;
            let turn = Turn::Waiting(QueuePlace {
                number,
                held_until: self.held_until,
            });
            next.turn
                .send_if_modified(|seen| std::mem::replace(seen, turn) != turn);
            last_model = Some(next.model);
        }
    }
}

#[derive(Default)]
pub(crate) struct HermesQueue {
    line: Mutex<Line>,
}

impl HermesQueue {
    fn lock(&self) -> MutexGuard<'_, Line> {
        self.line.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn join(self: &Arc<Self>, model: &str) -> HermesSlot {
        self.join_at(model, Instant::now())
    }

    pub(crate) fn release_hold(&self) {
        let mut line = self.lock();
        if line.held_until.is_some() {
            line.free();
            line.advance(Instant::now());
        }
    }

    fn join_at(self: &Arc<Self>, model: &str, now: Instant) -> HermesSlot {
        let first_place = QueuePlace {
            number: 1,
            held_until: None,
        };
        let (sender, turn) = watch::channel(Turn::Waiting(first_place));
        let mut line = self.lock();
        line.last_id += 1;
        let id = line.last_id;
        line.waiting.push(Waiter {
            id,
            model: model.to_string(),
            since: now,
            overtaken: 0,
            turn: Arc::new(sender),
        });
        line.advance(now);
        drop(line);
        HermesSlot {
            queue: self.clone(),
            id,
            turn,
        }
    }
}

pub(crate) struct HermesSlot {
    queue: Arc<HermesQueue>,
    id: u64,
    turn: watch::Receiver<Turn>,
}

impl HermesSlot {
    pub(crate) async fn wait(&mut self, mut on_place: impl FnMut(QueuePlace)) -> Option<()> {
        loop {
            let turn = *self.turn.borrow_and_update();
            match turn {
                Turn::Now => return Some(()),
                Turn::Waiting(place) => on_place(place),
            }
            self.turn.changed().await.ok()?;
        }
    }

    pub(crate) fn release_after(self, limit: Duration) {
        {
            let mut line = self.queue.lock();
            let hold = TimeDelta::from_std(limit).unwrap_or(TimeDelta::MAX);
            line.held_until = Utc::now().checked_add_signed(hold);
            line.tell_places(Instant::now());
        }
        tokio::spawn(async move {
            tokio::time::sleep(limit).await;
            drop(self);
        });
    }
}

impl Drop for HermesSlot {
    fn drop(&mut self) {
        let mut line = self.queue.lock();
        if line.running == Some(self.id) {
            line.free();
        } else {
            line.waiting.retain(|w| w.id != self.id);
        }
        line.advance(Instant::now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(slot: &HermesSlot) -> Option<usize> {
        match *slot.turn.borrow() {
            Turn::Now => None,
            Turn::Waiting(place) => Some(place.number),
        }
    }

    fn run_all(mut slots: Vec<(&'static str, HermesSlot)>) -> Vec<&'static str> {
        let mut order = Vec::new();
        while !slots.is_empty() {
            let running: Vec<usize> = (0..slots.len())
                .filter(|i| place(&slots[*i].1).is_none())
                .collect();
            assert_eq!(running.len(), 1, "after {order:?}");
            order.push(slots.remove(running[0]).0);
        }
        order
    }

    #[test]
    fn turns_run_one_at_a_time_in_the_order_they_came() {
        let queue = Arc::new(HermesQueue::default());
        let slots: Vec<_> = ["a", "b", "c"].map(|n| (n, queue.join("qwen4"))).into();
        let places: Vec<_> = slots.iter().map(|(_, s)| place(s)).collect();
        assert_eq!(places, [None, Some(1), Some(2)]);
        assert_eq!(run_all(slots), ["a", "b", "c"]);
    }

    #[test]
    fn turns_for_the_loaded_model_go_first_and_the_shown_place_says_so() {
        let queue = Arc::new(HermesQueue::default());
        let slots = vec![
            ("q1", queue.join("qwen4")),
            ("g1", queue.join("glimmer")),
            ("q2", queue.join("qwen4")),
            ("g2", queue.join("glimmer")),
            ("q3", queue.join("qwen4")),
        ];
        let places: Vec<_> = slots.iter().map(|(_, s)| place(s)).collect();
        assert_eq!(places, [None, Some(3), Some(1), Some(4), Some(2)]);
        assert_eq!(run_all(slots), ["q1", "q2", "q3", "g1", "g2"]);
    }

    #[test]
    fn a_turn_is_overtaken_three_times_at_most() {
        let queue = Arc::new(HermesQueue::default());
        let mut running = queue.join("qwen4");
        let other = queue.join("glimmer");
        for _ in 0..MAX_OVERTAKEN {
            let next = queue.join("qwen4");
            assert_eq!((place(&next), place(&other)), (Some(1), Some(2)));
            running = next;
            assert_eq!(place(&running), None);
        }
        let late = queue.join("qwen4");
        assert_eq!((place(&other), place(&late)), (Some(1), Some(2)));
        drop(running);
        assert_eq!((place(&other), place(&late)), (None, Some(1)));
    }

    #[test]
    fn a_turn_that_waited_ten_minutes_is_not_overtaken() {
        for (waited, is_overtaken) in [
            (MAX_PATIENCE - Duration::from_secs(1), true),
            (MAX_PATIENCE, false),
        ] {
            let queue = Arc::new(HermesQueue::default());
            let now = Instant::now() + MAX_PATIENCE;
            let _running = queue.join_at("qwen4", now);
            let other = queue.join_at("glimmer", now - waited);
            let same = queue.join_at("qwen4", now);
            let places = if is_overtaken { (2, 1) } else { (1, 2) };
            let seen = (place(&other), place(&same));
            assert_eq!(seen, (Some(places.0), Some(places.1)), "{waited:?}");
        }
    }

    #[test]
    fn a_turn_that_leaves_frees_its_place() {
        let queue = Arc::new(HermesQueue::default());
        let running = queue.join("qwen4");
        let gone = queue.join("qwen4");
        let next = queue.join("qwen4");
        drop(gone);
        assert_eq!(place(&next), Some(1));
        drop(running);
        assert_eq!(place(&next), None);
    }

    #[tokio::test]
    async fn a_lost_turn_keeps_the_slot_until_its_limit_and_says_why() {
        let queue = Arc::new(HermesQueue::default());
        let running = queue.join("qwen4");
        let mut next = queue.join("qwen4");
        running.release_after(Duration::from_millis(200));
        let mut is_held = Vec::new();
        let asked = Instant::now();
        next.wait(|p| is_held.push(p.held_until.is_some())).await;
        assert!(asked.elapsed() >= Duration::from_millis(150));
        assert_eq!(is_held, [true]);
        let later = queue.join("qwen4");
        assert!(matches!(
            *later.turn.borrow(),
            Turn::Waiting(QueuePlace {
                held_until: None,
                ..
            })
        ));
    }

    #[tokio::test]
    async fn a_held_slot_can_be_released_early_and_a_running_turn_cannot() {
        let queue = Arc::new(HermesQueue::default());
        let running = queue.join("qwen4");
        let next = queue.join("qwen4");
        let last = queue.join("qwen4");
        queue.release_hold();
        assert_eq!((place(&next), place(&last)), (Some(1), Some(2)));

        running.release_after(Duration::from_millis(100));
        queue.release_hold();
        assert_eq!((place(&next), place(&last)), (None, Some(1)));
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!((place(&next), place(&last)), (None, Some(1)));
        drop(next);
        assert_eq!(place(&last), None);
    }
}
