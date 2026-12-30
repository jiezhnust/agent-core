//! Host-owned wall-clock budget; core already understands cancellation.
use agent_core::CancellationToken;
use std::{sync::mpsc, thread, time::Duration};

pub struct Deadline {
    pub cancel: CancellationToken,
    done: Option<mpsc::Sender<()>>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Deadline {
    pub fn new(duration: Duration) -> Self {
        let cancel = CancellationToken::default();
        let signal = cancel.clone();
        let (done, wait) = mpsc::channel();
        let worker = thread::spawn(move || {
            if matches!(wait.recv_timeout(duration), Err(mpsc::RecvTimeoutError::Timeout)) { signal.cancel(); }
        });
        Self { cancel, done: Some(done), worker: Some(worker) }
    }
}
impl Drop for Deadline {
    fn drop(&mut self) {
        if let Some(done) = self.done.take() { let _ = done.send(()); }
        if let Some(worker) = self.worker.take() { let _ = worker.join(); }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cancels_at_deadline_and_does_not_leave_timer_after_completion() {
        let deadline = Deadline::new(Duration::from_millis(10));
        let until = std::time::Instant::now() + Duration::from_secs(2);
        while !deadline.cancel.is_cancelled() && std::time::Instant::now() < until {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(deadline.cancel.is_cancelled());
        let deadline = Deadline::new(Duration::from_secs(10));
        let token = deadline.cancel.clone();
        drop(deadline);
        assert!(!token.is_cancelled());
    }
}
