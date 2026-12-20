#[cfg(all(windows, not(test)))]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(test)]
use std::sync::atomic::{AtomicBool, Ordering};

use super::error::SerializedError;

/// Per-attempt deadline for the `tasklist` game process probe (spec §9.2
/// step 7); a probe that does not finish in time is fail-closed, blocking
/// the mutation command. Real machines under load (antivirus scans, spinning
/// disks) regularly exceed a 3 s budget, which turned every mutating command
/// into `rext.game_check_failed`; 8 s plus a second attempt keeps the
/// fail-closed contract usable.
#[cfg(not(test))]
const GAME_CHECK_TIMEOUT: Duration = Duration::from_secs(8);
/// Detection attempts before the fail-closed error is surfaced.
#[cfg(not(test))]
const GAME_CHECK_ATTEMPTS: usize = 2;
/// Poll interval for `Child::try_wait`.
const PROCESS_POLL_INTERVAL: Duration = Duration::from_millis(20);
/// How long one game-process probe result remains valid (feedback #9).
///
/// Every mutating command probes for `rwr_game.exe`; a real `tasklist` run
/// costs 1–3 s (worst case 16 s with the retry), which made each action feel
/// slow. A 3 s TTL collapses bursts (`reorder` then `enable` then `disable`,
/// ...) into a single probe.
#[cfg(not(test))]
const GAME_PROBE_TTL: Duration = Duration::from_secs(3);

/// Last real probe result and the instant it was taken.
///
/// Only [`probe_game_running_cached`] touches this at runtime; tests drive the
/// same lookup/store helpers with an explicit clock instead of sleeping.
static GAME_PROBE_CACHE: Mutex<Option<(Instant, bool)>> = Mutex::new(None);

/// Test override for the real process probe.
#[cfg(test)]
pub(super) static TEST_GAME_RUNNING: AtomicBool = AtomicBool::new(false);
/// Serializes tests that flip [`TEST_GAME_RUNNING`].
#[cfg(test)]
pub(super) static TEST_GAME_STATE_LOCK: Mutex<()> = Mutex::new(());

/// Whether a platform can probe for the game process (spec §9.2 step 7).
///
/// Kept independent of `cfg` so the platform decision is testable on every
/// host; only Windows can run `tasklist` against `rwr_game.exe`.
pub(super) fn platform_supports_game_process_detection(platform: &str) -> bool {
    platform.eq_ignore_ascii_case("windows")
}

/// Whether `rwr_game.exe` is currently running (spec §9.2 step 7).
///
/// Only the Tauri command wrappers call this. The command cores take the flag
/// as an argument so tests can inject the state; unit tests also override the
/// detection itself here to regression-test the public wrappers.
#[cfg(test)]
pub(super) fn detect_game_running() -> Result<bool, SerializedError> {
    Ok(TEST_GAME_RUNNING.load(Ordering::SeqCst))
}

/// Borrow the probe cache, recovering from a poisoned mutex.
///
/// The cache holds no invariant beyond "the last probe result", so a panic in
/// an unrelated critical section must not take every mutating command down.
pub(super) fn game_probe_cache() -> MutexGuard<'static, Option<(Instant, bool)>> {
    GAME_PROBE_CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Return the cached probe result when it is younger than `ttl`.
///
/// `now` is a parameter so the TTL policy is testable without sleeping; an
/// entry exactly `ttl` old is stale.
pub(super) fn probe_cache_lookup(now: Instant, ttl: Duration) -> Option<bool> {
    let cached = *game_probe_cache();
    cached
        .filter(|(taken_at, _)| now.saturating_duration_since(*taken_at) < ttl)
        .map(|(_, running)| running)
}

/// Store one probe result taken at `now`.
pub(super) fn probe_cache_store(now: Instant, running: bool) {
    *game_probe_cache() = Some((now, running));
}

/// Probe the game process, reusing a result younger than `ttl`.
///
/// Both the clock and the probe are injected so the TTL policy can be
/// exercised without a real `tasklist` run and without sleeping. A failed
/// probe is never cached: a transient timeout must not be pinned for the whole
/// TTL.
pub(super) fn probe_game_running_cached(
    now: Instant,
    ttl: Duration,
    probe: impl FnOnce() -> Result<bool, SerializedError>,
) -> Result<bool, SerializedError> {
    if let Some(running) = probe_cache_lookup(now, ttl) {
        return Ok(running);
    }
    let running = probe()?;
    probe_cache_store(now, running);
    Ok(running)
}

/// Whether `rwr_game.exe` is currently running (spec §9.2 step 7).
///
/// The result is cached for [`GAME_PROBE_TTL`], measured from the instant the
/// probe starts, so a slow probe shortens the window (it only ever expires
/// sooner, never later). A burst of mutating commands therefore triggers one
/// `tasklist` probe instead of one per command (#9).
///
/// Race window: the game can start after a cached "not running" answer.
/// Within that TTL window every write to `rwr_game.exe` fails on the OS file
/// lock, so the install/uninstall transactions roll back; `plugins.yaml`
/// writes in the same window are accepted, and because they commit inside the
/// same transaction they are rolled back with it — no half-applied state.
#[cfg(not(test))]
pub(super) fn detect_game_running() -> Result<bool, SerializedError> {
    if !platform_supports_game_process_detection(std::env::consts::OS) {
        return Err(SerializedError::new(
            "rext.game_check_unsupported",
            "§9.2",
            format!(
                "game process detection is not supported on {}",
                std::env::consts::OS
            ),
        ));
    }
    probe_game_running_cached(Instant::now(), GAME_PROBE_TTL, probe_game_running)
}

/// Windows `CREATE_NO_WINDOW` process flag: console tools like `tasklist`
/// would otherwise flash a console window on every mutating command.
#[cfg(all(windows, not(test)))]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// One fail-closed `tasklist` probe, retried once before surfacing the error.
#[cfg(not(test))]
fn probe_game_running() -> Result<bool, SerializedError> {
    let mut last_error = None;
    for _ in 0..GAME_CHECK_ATTEMPTS {
        let mut command = Command::new("tasklist");
        command.args(["/FI", "IMAGENAME eq rwr_game.exe", "/FO", "CSV", "/NH"]);
        // Hide the console window this console tool would otherwise pop up
        // on every mutating command (user feedback #1). Windows-only API;
        // other platforms short-circuit before this fn is called.
        #[cfg(windows)]
        command.creation_flags(CREATE_NO_WINDOW);
        match run_process_with_timeout(&mut command, GAME_CHECK_TIMEOUT) {
            Ok(output) if output.status.success() => {
                return Ok(tasklist_reports_game(&String::from_utf8_lossy(
                    &output.stdout,
                )));
            }
            Ok(output) => {
                last_error = Some(game_check_failed(format!(
                    "tasklist exited with {}: {}",
                    output.status,
                    String::from_utf8_lossy(&output.stderr).trim()
                )));
            }
            Err(error) => last_error = Some(error),
        }
    }
    Err(last_error.unwrap_or_else(|| game_check_failed("game process probe did not run")))
}

/// Run one process with a hard deadline.
///
/// Polls `try_wait` instead of blocking in `output()`, so a hung `tasklist`
/// cannot stall a mutation command. On timeout (or a wait failure) the child is
/// killed and reaped, and a fail-closed `rext.game_check_failed` is returned.
pub(super) fn run_process_with_timeout(
    command: &mut Command,
    timeout: Duration,
) -> Result<Output, SerializedError> {
    let program = command.get_program().to_string_lossy().into_owned();
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| game_check_failed(format!("failed to start `{program}`: {error}")))?;
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => {
                return child.wait_with_output().map_err(|error| {
                    game_check_failed(format!("failed to read `{program}` output: {error}"))
                });
            }
            Ok(None) => {
                let now = Instant::now();
                if now >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(game_check_failed(format!(
                        "`{program}` did not finish within {} ms",
                        timeout.as_millis()
                    )));
                }
                thread::sleep((deadline - now).min(PROCESS_POLL_INTERVAL));
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(game_check_failed(format!(
                    "failed to wait for `{program}`: {error}"
                )));
            }
        }
    }
}

fn game_check_failed(message: impl Into<String>) -> SerializedError {
    SerializedError::new("rext.game_check_failed", "§9.2", message)
}

/// Return the first field of one `tasklist` output line.
///
/// Handles quoted CSV fields (including embedded commas and doubled quotes),
/// unquoted CSV fields and the default table output. Unterminated quotes yield
/// `None` rather than a partial match.
fn first_process_field(line: &str) -> Option<String> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix('"') {
        let mut value = String::new();
        let mut characters = rest.chars();
        while let Some(character) = characters.next() {
            if character == '"' {
                if characters.as_str().starts_with('"') {
                    value.push('"');
                    characters.next();
                } else {
                    return Some(value);
                }
            } else {
                value.push(character);
            }
        }
        None
    } else {
        Some(
            trimmed
                .split(|character: char| character == ',' || character.is_whitespace())
                .next()
                .unwrap_or("")
                .to_string(),
        )
    }
}

/// Parse `tasklist` output for the game image name.
///
/// Only an exact first-column match of `rwr_game.exe` (case insensitive) counts,
/// so a comma inside another image name never produces a false positive.
pub(super) fn tasklist_reports_game(output: &str) -> bool {
    output.lines().any(|line| {
        first_process_field(line).is_some_and(|field| field.eq_ignore_ascii_case("rwr_game.exe"))
    })
}

/// Block a mutating command while the game is running (spec §9.2 step 7).
pub(super) fn ensure_game_not_running(game_running: bool) -> Result<(), SerializedError> {
    if game_running {
        Err(SerializedError::game_running())
    } else {
        Ok(())
    }
}

/// Validate and normalize the configured game directory (spec §9.2).
///
/// An empty value (after trimming) uses the shared `game_dir_missing`
/// semantics. A relative value is rejected instead of being resolved against
/// the process working directory; UNC paths are absolute and therefore
/// accepted.
pub(super) fn ensure_game_dir_configured(
    game_dir: &Path,
    missing_code: &'static str,
) -> Result<PathBuf, SerializedError> {
    let raw = game_dir.to_string_lossy();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(SerializedError::new(
            missing_code,
            "§9.2",
            "game directory is not configured",
        ));
    }
    let normalized = PathBuf::from(trimmed);
    if !normalized.is_absolute() {
        return Err(SerializedError::new(
            "rext.game_dir_invalid",
            "§9.2",
            "game directory must be an absolute path",
        ));
    }
    Ok(normalized)
}
