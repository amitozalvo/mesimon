//! One absolute budget for an entire open worker, including gate contention,
//! client process I/O and all retries. A poll or a spawn outside this worker
//! does not inherit the request's callback or deadline.
use std::cell::RefCell;
use std::io::{self, Read};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

struct Open {
    until: Instant,
    notify: Option<Box<dyn FnOnce()>>,
}

thread_local! {
    static OPEN:RefCell<Option<Open>>=const {RefCell::new(None)};
}

/// Run on the dedicated worker for this request. Progress fires at most once.
pub fn during_open<T>(
    until: Instant,
    notify: impl FnOnce() + 'static,
    work: impl FnOnce() -> T,
) -> T {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            OPEN.take();
        }
    }
    OPEN.set(Some(Open { until, notify: Some(Box::new(notify)) }));
    let _reset = Reset;
    work()
}

pub(super) fn repairing() {
    if let Some(notify) = OPEN.with_borrow_mut(|o| o.as_mut()?.notify.take()) {
        notify();
    }
}

fn limit() -> Option<Instant> {
    OPEN.with_borrow(|o| o.as_ref().map(|o| o.until))
}

pub(super) fn deadline(wait: Duration) -> Instant {
    let end = Instant::now() + wait;
    limit().map_or(end, |until| until.min(end))
}

pub(super) fn check() -> io::Result<()> {
    if limit().is_some_and(|t| Instant::now() >= t) {
        return Err(io::ErrorKind::TimedOut.into());
    }
    Ok(())
}

pub(super) fn lock(gate: &std::sync::Mutex<()>) -> io::Result<std::sync::MutexGuard<'_, ()>> {
    if limit().is_none() {
        return Ok(gate.lock().unwrap_or_else(|p| p.into_inner()));
    }
    loop {
        check()?;
        match gate.try_lock() {
            Ok(guard) => return Ok(guard),
            Err(std::sync::TryLockError::Poisoned(e)) => return Ok(e.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => {
                std::thread::sleep(Duration::from_millis(2))
            }
        }
    }
}

// Reading both pipes concurrently prevents a full pipe from blocking exit.
// A wrapper's descendant can hold a pipe after the client exits, so the
// reads share the budget too. Only our own short-lived client is killed.
pub(super) fn output(command: &mut Command) -> io::Result<Output> {
    let Some(until) = limit() else { return command.output() };
    check()?;
    let mut child =
        command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    fn drain(mut r: impl Read + Send + 'static) -> std::sync::mpsc::Receiver<io::Result<Vec<u8>>> {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut data = Vec::new();
            let _ = tx.send(r.read_to_end(&mut data).map(|_| data));
        });
        rx
    }
    let stdout = drain(child.stdout.take().expect("piped"));
    let stderr = drain(child.stderr.take().expect("piped"));
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= until {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::ErrorKind::TimedOut.into());
        }
        std::thread::sleep(Duration::from_millis(2));
    };
    let left = || until.saturating_duration_since(Instant::now());
    Ok(Output {
        status,
        stdout: stdout.recv_timeout(left()).map_err(|_| io::ErrorKind::TimedOut)??,
        stderr: stderr.recv_timeout(left()).map_err(|_| io::ErrorKind::TimedOut)??,
    })
}
