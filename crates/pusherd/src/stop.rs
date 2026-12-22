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
    check().map_err(io::Error::other)?;
    let mut child = cmd.process_group(0)
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let read = |mut pipe: Box<dyn Read + Send>| std::thread::spawn(move || {
        let mut buf = Vec::new();
        pipe.read_to_end(&mut buf).map(|_| buf)
    });
    let stdout = read(Box::new(child.stdout.take().unwrap()));
    let stderr = read(Box::new(child.stderr.take().unwrap()));
    let status = (|| {
        if let Some(bytes) = input {
            child.stdin.take().unwrap().write_all(bytes)?;
        }
        loop {
            check().map_err(io::Error::other)?;
            if let Some(status) = child.try_wait()? { return Ok::<_,io::Error>(status); }
            std::thread::sleep(Duration::from_millis(40));
        }
    })();
    if status.is_err() {
        crate::runner::kill_group(child.id());
        let _ = child.kill();
        let _ = child.wait();
    }
    let stdout = stdout.join().map_err(|_| io::Error::other("stdout unavailable"))??;
    let stderr = stderr.join().map_err(|_| io::Error::other("stderr unavailable"))??;
    Ok(Output { status: status?, stdout, stderr })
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
