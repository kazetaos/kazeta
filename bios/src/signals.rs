// Termination signal handling for the launcher.
// Instead of dying on SIGTERM/SIGINT/SIGHUP, the signal is recorded and
// forwarded to the running child so the normal cleanup path still runs.

use std::process::{Child, ExitStatus};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use signal_hook::iterator::Signals;

const POLL_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Clone)]
pub struct Terminated(Arc<AtomicBool>);

impl Terminated {
    pub fn get(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// Start catching termination signals; must be called before spawning children
pub fn install() -> Terminated {
    let flag = Arc::new(AtomicBool::new(false));
    match Signals::new([SIGTERM, SIGINT, SIGHUP]) {
        Ok(mut signals) => {
            let thread_flag = flag.clone();
            thread::spawn(move || {
                for sig in signals.forever() {
                    eprintln!("Received signal {}, shutting down", sig);
                    thread_flag.store(true, Ordering::Relaxed);
                }
            });
        }
        Err(e) => eprintln!("Failed to install signal handlers: {}", e),
    }
    Terminated(flag)
}

/// Wait for `child` to exit, passing on SIGTERM once `stop` returns true (e.g. after a
/// termination signal) and killing it, along with every process it started, if it is still
/// running after `kill_timeout`
pub fn wait_child(child: &mut Child, stop: &dyn Fn() -> bool, kill_timeout: Duration) -> std::io::Result<ExitStatus> {
    let mut forwarded_at: Option<Instant> = None;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }

        // the child has not been reaped yet, so its pid cannot have been reused
        if stop() {
            match forwarded_at {
                None => {
                    unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) };
                    forwarded_at = Some(Instant::now());
                }
                Some(at) if at.elapsed() > kill_timeout => {
                    eprintln!("Child {} did not exit, killing it and everything it started", child.id());
                    kill_descendants(child.id());
                    let _ = child.kill();
                }
                _ => {}
            }
        }

        thread::sleep(POLL_INTERVAL);
    }
}

/// How many times the processes below a child are looked for and killed, for those that were
/// started or moved under it meanwhile
const KILL_ROUNDS: usize = 20;
const KILL_ROUND_INTERVAL: Duration = Duration::from_millis(50);

/// Kill every process below `pid`, before `pid` itself is killed. Killing only `pid` would leave
/// them running, reparented to init, where nothing stops them: a game that ignores SIGTERM (e.g.
/// Wine, which is still shutting down) keeps holding the cart mount, the controllers, the games'
/// Xwayland server and the pipe its output is logged from, which breaks the next game.
/// gamescopereaper, which games run under, is a subreaper, so whatever the game leaves behind
/// stays below it until it is killed.
fn kill_descendants(pid: u32) {
    for _ in 0..KILL_ROUNDS {
        let pids = descendants(pid);
        if pids.is_empty() {
            return;
        }
        for pid in pids {
            unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
        }
        thread::sleep(KILL_ROUND_INTERVAL);
    }
    eprintln!("Processes started by {} are still running after being killed", pid);
}

/// The live processes below `pid`, from /proc; zombies are left out, as they are already gone
/// and only wait for their parent to collect them
fn descendants(pid: u32) -> Vec<u32> {
    // (pid, parent pid) of every live process
    let processes: Vec<(u32, u32)> = std::fs::read_dir("/proc")
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|entry| entry.file_name().to_str()?.parse::<u32>().ok())
                .filter_map(|pid| {
                    let stat = std::fs::read_to_string(format!("/proc/{}/stat", pid)).ok()?;
                    let (state, ppid) = parse_stat(&stat)?;
                    (state != 'Z' && state != 'X').then_some((pid, ppid))
                })
                .collect()
        })
        .unwrap_or_default();

    let mut found = Vec::new();
    let mut parents = vec![pid];
    while let Some(parent) = parents.pop() {
        for &(child, ppid) in &processes {
            if ppid == parent && !found.contains(&child) {
                found.push(child);
                parents.push(child);
            }
        }
    }
    found
}

/// State and parent pid from the contents of /proc/<pid>/stat: `pid (comm) state ppid ...`,
/// where comm may itself contain spaces and parentheses
fn parse_stat(stat: &str) -> Option<(char, u32)> {
    let mut fields = stat[stat.rfind(')')? + 1..].split_whitespace();
    let state = fields.next()?.chars().next()?;
    let ppid = fields.next()?.parse().ok()?;
    Some((state, ppid))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn parses_stat_with_odd_names() {
        assert_eq!(parse_stat("1234 (wine) S 1200 1234 1234 0 -1"), Some(('S', 1200)));
        assert_eq!(parse_stat("1234 (a) b (c) Z 7 1 1"), Some(('Z', 7)));
        assert_eq!(parse_stat("garbage"), None);
    }

    #[test]
    fn kills_processes_left_behind_by_a_stuck_child() {
        // a parent that ignores SIGTERM, with a grandchild in a session of its own that does too
        let mut child = Command::new("sh")
            .args(["-c", "trap '' TERM; setsid sh -c \"trap '' TERM; sleep 60\" & sleep 60"])
            .spawn()
            .unwrap();
        // wait for the grandchild to show up
        let started = Instant::now();
        while descendants(child.id()).len() < 2 && started.elapsed() < Duration::from_secs(5) {
            thread::sleep(Duration::from_millis(10));
        }
        let left = descendants(child.id());
        assert!(left.len() >= 2, "expected the shell's processes, found {:?}", left);

        wait_child(&mut child, &|| true, Duration::from_millis(200)).unwrap();
        thread::sleep(Duration::from_millis(100));
        for pid in left {
            let alive = std::fs::read_to_string(format!("/proc/{}/stat", pid))
                .ok()
                .and_then(|stat| parse_stat(&stat))
                .is_some_and(|(state, _)| state != 'Z' && state != 'X');
            assert!(!alive, "process {} is still running", pid);
        }
    }
}
