//! The tray's worker can sleep until the next deadline, a network change,
//! an authentication completion or shutdown. Keep the CLI's AtomicBool API.
use std::sync::{Condvar, Mutex};
use std::time::Duration;

#[derive(Default)]
struct Pending {
    check: bool,
    completed: bool,
}
#[derive(Default)]
pub struct MonitorEvents {
    pending: Mutex<Pending>,
    ready: Condvar,
    stopped: std::sync::atomic::AtomicBool,
}
impl MonitorEvents {
    pub fn recheck(&self) {
        self.pending.lock().unwrap().check = true;
        self.ready.notify_all();
    }
    pub fn stop(&self) {
        let _guard = self.pending.lock().unwrap();
        self.stopped
            .store(true, std::sync::atomic::Ordering::Release);
        self.ready.notify_all();
    }
    pub fn stopped(&self) -> &std::sync::atomic::AtomicBool {
        &self.stopped
    }
    fn done(&self) {
        self.pending.lock().unwrap().completed = true;
        self.ready.notify_all();
    }
    fn running(&self) -> bool {
        !self.stopped.load(std::sync::atomic::Ordering::Acquire)
    }
    pub(super) fn wait(&self, timeout: Duration) -> (bool, bool) {
        let (mut p, _) = self
            .ready
            .wait_timeout_while(self.pending.lock().unwrap(), timeout, |p| {
                self.running() && !p.check && !p.completed
            })
            .unwrap();
        let signals = std::mem::take(&mut *p);
        (signals.check, signals.completed)
    }
    pub(super) fn delay(&self, timeout: Duration) -> bool {
        // A probe signal must not shorten the portal's verification delay.
        let _wait = self
            .ready
            .wait_timeout_while(self.pending.lock().unwrap(), timeout, |_| self.running())
            .unwrap();
        self.running()
    }
}

// Wake even if a scoped authentication task unwinds before returning its result.
pub(super) struct Completion<'a>(pub Option<&'a MonitorEvents>);
impl Drop for Completion<'_> {
    fn drop(&mut self) {
        if let Some(events) = self.0 {
            events.done();
        }
    }
}

#[test]
fn separate_completion_and_coalesced_checks() {
    let signal = MonitorEvents::default();
    signal.recheck();
    signal.recheck();
    drop(Completion(Some(&signal)));
    assert_eq!(signal.wait(Duration::from_secs(30)), (true, true));
    assert_eq!(signal.wait(Duration::ZERO), (false, false));
    signal.stop();
    assert!(!signal.delay(Duration::from_secs(30)));
    assert_eq!(signal.wait(Duration::from_secs(30)), (false, false));
}
