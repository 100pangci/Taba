// Task control: pause, resume, cancel and the non-blocking progress sampler.
// Every case uses its own sandbox and never touches a user archive.
use std::sync::{
    Arc, Barrier,
    atomic::{AtomicBool, Ordering},
};
use std::thread;
use std::time::{Duration, Instant};
use taba_core::*;

/// Deterministic schedule so a failure can be replayed with the same seed.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn pick(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

fn wait_for(c: &Control, ready: impl Fn(&Progress) -> bool) -> Progress {
    let started = Instant::now();
    loop {
        let p = c.snapshot();
        if ready(&p) {
            return p;
        }
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "timeout, last state {p:?}"
        );
        thread::yield_now();
    }
}

#[test]
fn sample_updates_progress_without_pausing_or_blocking() {
    let c = Control::default();
    c.sample(|p| {
        p.bytes = 42;
        p.done = 3;
        p.items = 1;
    })
    .unwrap();
    let p = c.snapshot();
    assert_eq!((p.bytes, p.done, p.items), (42, 3, 1));
    assert_eq!(p.phase, Phase::Running);

    // A pending pause must stay visible: sampling never turns it into a
    // confirmed pause, and it never blocks the caller.
    c.pause();
    assert_eq!(c.snapshot().phase, Phase::Pausing);
    let started = Instant::now();
    c.sample(|p| p.bytes = 99).unwrap();
    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(c.snapshot().phase, Phase::Pausing);
    assert_eq!(c.snapshot().bytes, 99);

    // The blocking checkpoint is the only place a pause is confirmed.
    let w = c.clone();
    let worker = thread::spawn(move || w.check());
    wait_for(&c, |p| p.phase == Phase::Paused);
    c.cancel();
    assert_eq!(worker.join().unwrap().unwrap_err().code, Code::Cancelled);
}

#[test]
fn sample_observes_cancellation_and_terminal_states() {
    let c = Control::default();
    c.cancel();
    assert_eq!(c.sample(|_| {}).unwrap_err().code, Code::Cancelled);
    assert_eq!(c.snapshot().phase, Phase::Cancelling);

    let c = Control::default();
    c.commit().unwrap();
    c.sample(|p| p.bytes = 7).unwrap();
    assert_eq!(c.snapshot().bytes, 7);
    c.finish(Phase::Completed);
    assert_eq!(c.sample(|_| {}).unwrap_err().code, Code::Cancelled);
    assert_eq!(c.snapshot().phase, Phase::Completed);
}

#[test]
fn cancel_flag_reaches_a_paused_worker() {
    static FLAG: AtomicBool = AtomicBool::new(false);
    FLAG.store(false, Ordering::Release);
    let c = Control::default();
    c.set_cancel_flag(&FLAG);
    let w = c.clone();
    let worker = thread::spawn(move || -> Result<()> {
        loop {
            w.check()?;
            thread::sleep(Duration::from_millis(1));
        }
    });
    thread::sleep(Duration::from_millis(20));
    c.pause();
    wait_for(&c, |p| p.phase == Phase::Paused);
    // The host-close path only flips the flag; it must not need the lock that
    // the paused worker is holding.
    FLAG.store(true, Ordering::Release);
    let started = Instant::now();
    while !worker.is_finished() {
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "paused worker ignored the cancel flag (phase {:?})",
            c.snapshot().phase
        );
        thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(worker.join().unwrap().unwrap_err().code, Code::Cancelled);
    // The owner marks the terminal state; the task itself only reports the
    // cancellation request.
    assert_eq!(c.snapshot().phase, Phase::Cancelling);
    c.finish(Phase::Cancelled);
    assert_eq!(c.snapshot().phase, Phase::Cancelled);
}

#[test]
fn cancel_flag_reaches_a_conflict_waiter() {
    static FLAG: AtomicBool = AtomicBool::new(false);
    FLAG.store(false, Ordering::Release);
    let c = Control::default();
    c.set_cancel_flag(&FLAG);
    let w = c.clone();
    let worker = thread::spawn(move || {
        w.ask(Collision {
            path: "目标.txt".into(),
            source: "包.zip » 目标.txt".into(),
            incoming: "新内容".into(),
            existing: "旧内容".into(),
            type_mismatch: false,
        })
    });
    wait_for(&c, |p| p.phase == Phase::Waiting);
    FLAG.store(true, Ordering::Release);
    let started = Instant::now();
    while !worker.is_finished() {
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "conflict waiter ignored the cancel flag (phase {:?})",
            c.snapshot().phase
        );
        thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(worker.join().unwrap().unwrap_err().code, Code::Cancelled);
    assert!(c.snapshot().collision.is_none());
}

#[test]
fn answer_still_wins_over_a_pending_pause() {
    let c = Control::default();
    let w = c.clone();
    let worker = thread::spawn(move || {
        w.ask(Collision {
            path: "目标.txt".into(),
            source: "包.zip » 目标.txt".into(),
            incoming: "新内容".into(),
            existing: "旧内容".into(),
            type_mismatch: false,
        })
    });
    wait_for(&c, |p| p.phase == Phase::Waiting);
    c.answer(Conflict::Skip, false);
    let (answer, all) = worker.join().unwrap().unwrap();
    assert_eq!(answer, Conflict::Skip);
    assert!(!all);
    assert_eq!(c.snapshot().phase, Phase::Running);
}

#[test]
fn randomized_pause_resume_cancel_never_hangs() {
    for seed in 1..=200u64 {
        let c = Control::default();
        let gate = Arc::new(Barrier::new(2));
        let w = c.clone();
        let g = gate.clone();
        let worker = thread::spawn(move || {
            g.wait();
            loop {
                if w.update(|p| {
                    p.items += 1;
                    p.done += 1;
                })
                .is_err()
                {
                    return;
                }
            }
        });
        gate.wait();
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        for _ in 0..1 + rng.pick(30) {
            match rng.pick(10) {
                0..=5 => c.pause(),
                6..=7 => c.resume(),
                8 => c.cancel(),
                _ => {
                    let _ = c.snapshot();
                }
            }
            if rng.pick(4) == 0 {
                thread::yield_now();
            }
        }
        c.cancel();
        let started = Instant::now();
        while !worker.is_finished() {
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "seed {seed}: worker hung in {:?}",
                c.snapshot().phase
            );
            thread::sleep(Duration::from_millis(1));
        }
        worker.join().unwrap();
        let phase = c.snapshot().phase;
        assert!(
            phase.terminal() || phase == Phase::Cancelling,
            "seed {seed}: task left in {phase:?}"
        );
    }
}

#[test]
fn commit_and_cancel_have_a_single_winner() {
    let control = Control::default();
    control.pause();
    let worker = control.clone();
    let handle = thread::spawn(move || worker.commit());
    wait_for(&control, |p| p.phase == Phase::Paused);
    control.cancel();
    assert_eq!(handle.join().unwrap().unwrap_err().code, Code::Cancelled);
    control.waiting_form();
    assert_eq!(control.snapshot().phase, Phase::Cancelling);
    let next = Control::default();
    next.commit().unwrap();
    next.pause();
    next.cancel();
    assert_eq!(next.snapshot().phase, Phase::Commit);
    next.finish(Phase::Completed);
    next.finish(Phase::Cancelled);
    assert_eq!(next.snapshot().phase, Phase::Completed);
}

#[test]
fn cancellation_during_publication_stops_the_postflight_before_source_deletion() {
    let c = Control::default();
    c.commit().unwrap();
    c.cancel();
    assert_eq!(c.snapshot().phase, Phase::Commit);
    c.check().unwrap();
    assert_eq!(c.after_publication().unwrap_err().code, Code::Cancelled);
    let next = Control::default();
    next.commit().unwrap();
    next.after_publication().unwrap();
    assert_eq!(next.snapshot().phase, Phase::Running);
    next.cancel();
    assert_eq!(next.check().unwrap_err().code, Code::Cancelled);
}
