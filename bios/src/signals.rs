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
/// running after `kill_timeout`. Processes still below gamescopereaper `kill_timeout` after the
/// game it started exited are killed too: the reaper sends SIGTERM to everything left once the
/// game exits, or once gamescope shuts down (its window was closed), then waits for all of it.
/// When Wine gets SIGTERM, wineserver dies of it at the same time as the processes that need it
/// to act on theirs (usually winedevice.exe), which then wait in ntsync forever, and so do the
/// reaper, gamescope and the bios. Those are killed as soon as wineserver is gone
pub fn wait_child(child: &mut Child, stop: &dyn Fn() -> bool, kill_timeout: Duration) -> std::io::Result<ExitStatus> {
    let mut forwarded_at: Option<Instant> = None;
    let mut game: Option<ReapedGame> = None;
    let mut game_exited_at: Option<Instant> = None;
    let mut left_killed = false;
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

        match game {
            None => game = ReapedGame::find(child.id()),
            Some(found) if !left_killed && !is_alive(found.pid) => {
                let exited_at = *game_exited_at.get_or_insert_with(Instant::now);
                let left = descendants(found.reaper);
                let stuck_wine = is_stuck_wine(&left);
                if !left.is_empty() && (stuck_wine || exited_at.elapsed() > kill_timeout) {
                    if stuck_wine {
                        eprintln!("Wine processes the game left behind cannot exit without wineserver, killing them");
                    } else {
                        eprintln!("Processes the game left behind did not exit, killing them");
                    }
                    kill_descendants(found.reaper);
                    left_killed = true;
                }
            }
            _ => {}
        }

        thread::sleep(POLL_INTERVAL);
    }
}

/// The process gamescopereaper started for the game (the runtime's run script), as opposed to the
/// processes it leaves behind, which the reaper collects as a subreaper
#[derive(Clone, Copy)]
struct ReapedGame {
    reaper: u32,
    pid: u32,
}

impl ReapedGame {
    /// Look for gamescopereaper at or below `pid` and the one process it starts. Found before the
    /// game exits, as the reaper starts it right away and the launcher looks every POLL_INTERVAL
    fn find(pid: u32) -> Option<ReapedGame> {
        let reaper = std::iter::once(pid).chain(descendants(pid)).find(|&pid| {
            std::fs::read_to_string(format!("/proc/{}/comm", pid)).is_ok_and(|comm| comm.trim_end() == "gamescopereaper")
        })?;
        let children: Vec<u32> = descendants(reaper).into_iter().filter(|&child| parent(child) == Some(reaper)).collect();
        match children[..] {
            [pid] => Some(ReapedGame { reaper, pid }),
            _ => None,
        }
    }
}

/// Whether `pids` are all Wine processes, with no wineserver among them: those act on signals
/// through wineserver, so once it is gone they never exit (they wait in ntsync)
fn is_stuck_wine(pids: &[u32]) -> bool {
    let comm = |pid: u32| std::fs::read_to_string(format!("/proc/{}/comm", pid)).map(|comm| comm.trim_end().to_string());
    // Wine sets a process's command line to its Windows path, e.g. C:\windows\system32\winedevice.exe
    let is_wine = |pid: u32| {
        std::fs::read(format!("/proc/{}/cmdline", pid)).is_ok_and(|cmdline| is_windows_path(&cmdline))
    };
    !pids.is_empty()
        && pids.iter().all(|&pid| comm(pid).is_ok_and(|comm| comm != "wineserver") && is_wine(pid))
}

/// Whether `arg` starts with a drive letter, a colon and a backslash
fn is_windows_path(arg: &[u8]) -> bool {
    matches!(arg, [letter, b':', b'\\', ..] if letter.is_ascii_alphabetic())
}

fn is_alive(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{}/stat", pid))
        .ok()
        .and_then(|stat| parse_stat(&stat))
        .is_some_and(|(state, _)| state != 'Z' && state != 'X')
}

fn parent(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{}/stat", pid)).ok()?;
    parse_stat(&stat).map(|(_, ppid)| ppid)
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
            assert!(!is_alive(pid), "process {} is still running", pid);
        }
    }

    #[test]
    fn kills_wine_processes_left_without_wineserver_at_once() {
        let Ok(mut child) = Command::new("gamescopereaper")
            // a Wine process that ignores SIGTERM (Wine names it after its Windows path)
            .args(["--", "bash", "-c", "setsid bash -c \"trap '' TERM; exec -a 'C:\\\\windows\\\\system32\\\\winedevice.exe' sleep 60\" & sleep 0.5"])
            .spawn()
        else {
            eprintln!("gamescopereaper is not installed, skipping");
            return;
        };
        let started = Instant::now();
        // much longer than the test's run, so only the Wine check can end it in time
        assert!(wait_child(&mut child, &|| false, Duration::from_secs(60)).is_ok());
        assert!(started.elapsed() < Duration::from_secs(5), "took {:?}", started.elapsed());
    }

    #[test]
    fn recognizes_windows_paths() {
        assert!(is_windows_path(b"C:\\windows\\system32\\winedevice.exe\0"));
        assert!(is_windows_path(b"z:\\game.exe"));
        assert!(!is_windows_path(b"/usr/bin/wine\0"));
        assert!(!is_windows_path(b"./.kazeta/share/run"));
        assert!(!is_windows_path(b"C:"));
        assert!(!is_windows_path(b""));
    }

    #[test]
    fn kills_what_the_game_leaves_stuck_below_gamescopereaper() {
        let Ok(mut child) = Command::new("gamescopereaper")
            // the game exits at once, leaving behind a process that ignores SIGTERM
            .args(["--", "sh", "-c", "setsid sh -c \"trap '' TERM; sleep 60\" & sleep 0.5"])
            .spawn()
        else {
            eprintln!("gamescopereaper is not installed, skipping");
            return;
        };
        let started = Instant::now();
        let status = wait_child(&mut child, &|| false, Duration::from_millis(500));
        assert!(status.is_ok());
        assert!(started.elapsed() < Duration::from_secs(10), "took {:?}", started.elapsed());
    }
}
