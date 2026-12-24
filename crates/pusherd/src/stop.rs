//! Cancellation follows one chat turn, including its child tools and render worker.
//! No token is installed on unrelated daemon requests.
use std::cell::RefCell;
use std::io::{self, Read, Write};
use std::os::unix::process::CommandExt;
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
use std::time::Duration;

#[derive(Clone, Default)]
pub struct Token(Arc<AtomicBool>);

impl Token {
    pub fn stop(&self) { self.0.store(true, Ordering::Release); }
    pub fn stopped(&self) -> bool { self.0.load(Ordering::Acquire) }
}

thread_local! {
    static CURRENT: RefCell<Option<Token>> = const { RefCell::new(None) };
}

pub fn current() -> Option<Token> { CURRENT.with(|t| t.borrow().clone()) }
pub fn stopped() -> bool { CURRENT.with(|t| t.borrow().as_ref().is_some_and(Token::stopped)) }

pub fn scope<R>(token: Option<Token>, work: impl FnOnce() -> R) -> R {
    struct Reset(Option<Token>);
    impl Drop for Reset {
        fn drop(&mut self) { CURRENT.set(self.0.take()); }
    }
    let _reset = Reset(CURRENT.replace(token));
    work()
}

pub fn spawn(work: impl FnOnce() + Send + 'static) {
    let token = current();
    std::thread::spawn(move || scope(token, work));
}

pub fn check() -> Result<(), String> {
    if stopped() { Err("Stopped.".into()) } else { Ok(()) }
}

pub fn output(cmd: &mut Command) -> io::Result<Output> {
    if current().is_none() { return cmd.output(); }
    run(cmd, None)
}

// Keep curl config on stdin; never expose credentials as arguments.
pub fn run(cmd: &mut Command, input: Option<&[u8]>) -> io::Result<Output> {
    run_inner(cmd, input, None)
}

pub fn output_within(cmd: &mut Command, timeout: Duration) -> io::Result<Output> {
    run_inner(cmd, None, Some(timeout))
}

fn run_inner(cmd: &mut Command, input: Option<&[u8]>, timeout: Option<Duration>) -> io::Result<Output> {
    check().map_err(io::Error::other)?;
    let start = std::time::Instant::now();
    let mut child = cmd.process_group(0)
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let read = |mut pipe: Box<dyn Read + Send>| std::thread::spawn(move || {
        let mut buf = Vec::new();
        if timeout.is_some() {
            // Drain verbose tools without retaining unbounded output in memory.
            const MAX: u64 = 16 * 1024 * 1024;
            pipe.by_ref().take(MAX + 1).read_to_end(&mut buf)?;
            if buf.len() as u64 > MAX {
                io::copy(&mut pipe, &mut io::sink())?;
                return Err(io::Error::other("tool output exceeded 16 MiB"));
            }
            Ok(buf)
        } else {
            pipe.read_to_end(&mut buf).map(|_| buf)
        }
    });
    let stdout = read(Box::new(child.stdout.take().unwrap()));
    let stderr = read(Box::new(child.stderr.take().unwrap()));
    let status = (|| {
        if let Some(bytes) = input {
            child.stdin.take().unwrap().write_all(bytes)?;
        }
        loop {
            check().map_err(io::Error::other)?;
            // An exited CLI may leave a helper holding its pipes. Keep the
            // deadline active until both readers are done, before reaping it.
            if (timeout.is_none() || (stdout.is_finished() && stderr.is_finished()))
                && let Some(status) = child.try_wait()?
            {
                return Ok::<_,io::Error>(status);
            }
            if let Some(limit) = timeout && start.elapsed() >= limit {
                return Err(io::Error::new(io::ErrorKind::TimedOut,
                    format!("tool timed out after {} seconds", limit.as_secs_f32())));
            }
            std::thread::sleep(Duration::from_millis(40));
        }
    })();
    let status = status.inspect_err(|_| {
        crate::runner::kill_group(child.id());
        let _ = child.kill();
        let _ = child.wait();
    })?;
    let stdout = stdout.join().map_err(|_| io::Error::other("stdout unavailable"))??;
    let stderr = stderr.join().map_err(|_| io::Error::other("stderr unavailable"))??;
    Ok(Output { status, stdout, stderr })
}

#[test]
fn stopped_process_group_does_not_leave_a_helper_or_poison_the_next_job() {
    let token = Token::default();
    let signal = token.clone();
    let started = std::time::Instant::now();
    let handle = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        signal.stop();
    });
    let result = scope(Some(token), || output(Command::new("sh").args(["-c", "sleep 5 & wait"])));
    handle.join().unwrap();
    assert!(result.is_err() && started.elapsed() < Duration::from_secs(3));
    assert!(!stopped());
}

#[test]
fn a_stalled_renderer_releases_the_worker_without_a_chat_token() {
    let start = std::time::Instant::now();
    let result = output_within(Command::new("sh").args(["-c", "sleep 5 & wait"]), Duration::from_millis(120));
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
    assert!(start.elapsed() < Duration::from_secs(3));
    let next = output_within(Command::new("sh").args(["-c", "echo ready"]), Duration::from_secs(2)).unwrap();
    assert_eq!(next.stdout, b"ready\n");
}
