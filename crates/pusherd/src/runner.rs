//! Runs a model request by launching the owner's CLI. One at a time: a CLI
//! agent costs 100-200 MB and renders already need most of this machine's RAM.

use pusher_core::models::{self, ModelError, ModelRunner, Request};
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const MAX_OUTPUT: u64 = 8 * 1024 * 1024;
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

pub struct CliRunner;

fn read_capped(mut r: impl Read + Send + 'static) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = (&mut r).take(MAX_OUTPUT).read_to_end(&mut buf);
        // Keep draining so a chatty child never blocks on a full pipe.
        let _ = std::io::copy(&mut r, &mut std::io::sink());
        String::from_utf8_lossy(&buf).into_owned()
    })
}

pub(crate) fn kill_group(pid: u32) {
    let _ = Command::new("kill").args(["-KILL", "--", &format!("-{pid}")]).stderr(Stdio::null()).status();
}

/// Output of a finished process.
#[derive(Debug)]
pub struct Raw {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

/// Launch `argv` in a scratch directory, stdin closed, in its own process
/// group. At the deadline the whole group is killed, so no CLI helper lingers.
pub fn run_argv(argv: &[String], timeout: Duration) -> Result<Raw, ModelError> {
    crate::stop::check().map_err(ModelError::Failed)?;
    let (program, args) = argv.split_first().ok_or_else(|| ModelError::Missing("no command".into()))?;
    let scratch = std::env::temp_dir().join(format!("pusher-ai-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)));
    std::fs::create_dir_all(&scratch).map_err(|e| ModelError::Failed(format!("cannot create a scratch directory: {e}")))?;
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(scratch.clone());
    // opencode reads its project config from the working directory: run as a tool-less agent.
    std::fs::write(scratch.join("opencode.json"), models::opencode_config()).map_err(|e| ModelError::Failed(format!("cannot write the opencode config: {e}")))?;
    let mut child = Command::new(program)
        .args(args)
        .current_dir(&scratch)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
        .map_err(|e| ModelError::Missing(format!("{program}: {e}")))?;
    let out = read_capped(child.stdout.take().expect("piped"));
    let err = read_capped(child.stderr.take().expect("piped"));
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if crate::stop::stopped() || Instant::now() >= deadline => {
                kill_group(child.id());
                let _ = child.kill();
                let _ = child.wait();
                crate::stop::check().map_err(ModelError::Failed)?;
                return Err(ModelError::Timeout);
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(40)),
            Err(e) => return Err(ModelError::Failed(e.to_string())),
        }
    };
    // Any helper the CLI left behind dies with its group.
    kill_group(child.id());
    Ok(Raw { code: status.code(), stdout: out.join().unwrap_or_default(), stderr: err.join().unwrap_or_default() })
}

impl ModelRunner for CliRunner {
    fn run(&self, request: &Request) -> Result<models::Reply, ModelError> {
        let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let raw = run_argv(&request.argv(), request.timeout)?;
        let parsed = models::parse(request.provider, &raw.stdout, request.schema.as_ref());
        match (raw.code, parsed) {
            (Some(0), parsed) => parsed,
            // A failing exit often still explains itself in its JSON.
            (_, Err(e @ ModelError::Failed(_))) => Err(e),
            (code, _) => {
                let why: String = raw.stderr.trim().chars().take(300).collect();
                Err(ModelError::Failed(format!("exit {}: {}", code.map_or("signal".into(), |c| c.to_string()), if why.is_empty() { "no message".into() } else { why })))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pusher_core::models::Provider;

    fn sh(script: &str) -> Vec<String> {
        vec!["sh".into(), "-c".into(), script.into()]
    }

    #[test]
    fn captures_output_and_exit_code() {
        let raw = run_argv(&sh("echo out; echo err >&2; exit 3"), Duration::from_secs(5)).unwrap();
        assert_eq!((raw.code, raw.stdout.trim(), raw.stderr.trim()), (Some(3), "out", "err"));
    }

    #[test]
    fn a_missing_program_is_reported_as_missing() {
        assert!(matches!(run_argv(&["definitely-not-a-real-cli-xyz".into()], Duration::from_secs(5)), Err(ModelError::Missing(_))));
    }

    #[test]
    fn a_runaway_process_and_its_children_are_killed_at_the_deadline() {
        let marker = std::env::temp_dir().join(format!("pusher-runner-alive-{}", std::process::id()));
        let _ = std::fs::remove_file(&marker);
        // A helper outlives its parent's `sleep` unless the group is killed.
        let script = format!("(sleep 2; touch {}) & sleep 30", marker.display());
        let started = Instant::now();
        assert!(matches!(run_argv(&sh(&script), Duration::from_millis(300)), Err(ModelError::Timeout)));
        assert!(started.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(2500));
        assert!(!marker.exists(), "the helper must have been killed with the group");
    }

    #[test]
    fn runs_in_a_scratch_directory_with_stdin_closed_and_cleans_up() {
        let raw = run_argv(&sh("pwd; cat; echo done"), Duration::from_secs(5)).unwrap();
        let mut lines = raw.stdout.lines();
        let cwd = lines.next().unwrap().to_owned();
        assert!(cwd.contains("pusher-ai-"), "{cwd}");
        assert_eq!(lines.next(), Some("done"), "cat saw EOF immediately");
        assert!(!std::path::Path::new(&cwd).exists(), "scratch removed");
    }

    #[test]
    fn opencode_runs_as_a_tool_less_agent_declared_in_the_scratch_directory() {
        // The owner's default opencode agent may run shell commands; Pusher's calls must not.
        let raw = run_argv(&sh("cat opencode.json"), Duration::from_secs(5)).unwrap();
        let config: serde_json::Value = serde_json::from_str(&raw.stdout).unwrap();
        let agent = &config["agent"][models::OPENCODE_AGENT];
        assert_eq!(agent["mode"], "primary");
        assert_eq!(agent["permission"]["*"], "deny");
    }

    #[test]
    fn huge_output_is_capped_without_blocking_the_child() {
        let raw = run_argv(&sh("head -c 20000000 /dev/zero | tr '\\0' 'x'"), Duration::from_secs(20)).unwrap();
        assert_eq!(raw.code, Some(0));
        assert_eq!(raw.stdout.len() as u64, MAX_OUTPUT);
    }

    #[test]
    fn a_fake_cli_goes_through_the_real_parser() {
        // The runner finds `claude` on PATH; here a script stands in for it.
        let dir = std::env::temp_dir().join(format!("pusher-fake-claude-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let fixture = concat!(env!("CARGO_MANIFEST_DIR"), "/../pusher-core/fixtures/claude-structured.json");
        let script = dir.join("claude");
        std::fs::write(&script, format!("#!/bin/sh\ncat '{fixture}'\n")).unwrap();
        std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let mut argv = Request::new(Provider::Claude, "haiku", "hi", None).unwrap().argv();
        argv[0] = script.display().to_string();
        let raw = run_argv(&argv, Duration::from_secs(5)).unwrap();
        let reply = models::parse(Provider::Claude, &raw.stdout, None).unwrap();
        assert_eq!(reply.value["word"], "pusher");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
