#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;
use std::process::Command;

/// Maximum length of a ping host name or literal address (RFC 1035).
const MAX_PING_ADDRESS_LEN: usize = 253;
/// Smallest ping timeout accepted, in milliseconds.
const MIN_PING_TIMEOUT_MS: u64 = 100;
/// Largest ping timeout accepted, in milliseconds.
const MAX_PING_TIMEOUT_MS: u64 = 30_000;
/// Windows `CREATE_NO_WINDOW` process flag so `ping` never flashes a console.
#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Reject host names or addresses that could be read as `ping` options or
/// shell syntax. Only ASCII alphanumerics and `.` `-` `_` `:` `[` `]` are
/// accepted, no leading `-`, no whitespace or control characters.
fn validate_ping_address(address: &str) -> Result<(), String> {
    if address.is_empty() {
        return Err("Ping address must not be empty".to_string());
    }
    if address.len() > MAX_PING_ADDRESS_LEN {
        return Err(format!(
            "Ping address exceeds {} characters",
            MAX_PING_ADDRESS_LEN
        ));
    }
    if address.starts_with('-') {
        return Err("Ping address must not start with '-'".to_string());
    }
    if address.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("Ping address must not contain whitespace or control characters".to_string());
    }
    if !address
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '[' | ']'))
    {
        return Err("Ping address contains unsupported characters".to_string());
    }
    Ok(())
}

/// Clamp the ping timeout to the supported range `[100ms, 30s]`.
fn normalize_ping_timeout(timeout_ms: u64) -> u64 {
    timeout_ms.clamp(MIN_PING_TIMEOUT_MS, MAX_PING_TIMEOUT_MS)
}

/// Ping a server and return the latency in milliseconds
///
/// # Arguments
/// * `address` - Server IP address or hostname
/// * `_port` - Server port (kept for interface consistency with PingService, unused in ICMP ping)
/// * `timeout_ms` - Timeout in milliseconds (clamped to `[100ms, 30s]`)
///
/// # Returns
/// * `Ok(u64)` - Ping time in milliseconds
/// * `Err(String)` - Error message if ping failed
///
/// `async` on purpose: the ping probe blocks for the timeout; spawning it on
/// the blocking pool keeps the webview IPC thread responsive.
#[tauri::command]
pub async fn ping_server(address: String, _port: u16, timeout_ms: u64) -> Result<u64, String> {
    validate_ping_address(&address)?;
    let timeout_ms = normalize_ping_timeout(timeout_ms);
    tauri::async_runtime::spawn_blocking(move || ping_server_blocking(&address, timeout_ms))
        .await
        .map_err(|error| format!("Ping worker failed: {error}"))?
}

/// Blocking body of [`ping_server`] with an already validated address and
/// normalized timeout.
fn ping_server_blocking(address: &str, timeout_ms: u64) -> Result<u64, String> {
    let platform = std::env::consts::OS;
    match platform {
        "windows" => ping_windows(address, timeout_ms),
        "macos" => ping_macos(address, timeout_ms),
        "linux" => ping_linux(address, timeout_ms),
        _ => Err(format!("Unsupported platform: {}", platform)),
    }
}

/// Windows ping using a direct `ping` process
///
/// Windows ping command: `ping -n 1 -w <timeout_ms> <address>`
/// The `-w` parameter on Windows uses milliseconds. Spawned without a console
/// window (`CREATE_NO_WINDOW`).
fn ping_windows(address: &str, timeout_ms: u64) -> Result<u64, String> {
    let mut command = Command::new("ping");
    command.args(["-n", "1", "-w", &timeout_ms.to_string(), address]);
    #[cfg(target_os = "windows")]
    command.creation_flags(CREATE_NO_WINDOW);
    let output = command
        .output()
        .map_err(|e| format!("Failed to execute ping: {}", e))?;

    if !output.status.success() {
        return Err("Ping command failed".to_string());
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_windows_ping(&stdout)
}

/// Parse Windows ping output for latency
///
/// Example output:
/// ```text
/// Pinging 192.168.1.1 with 32 bytes of data:
/// Reply from 192.168.1.1: bytes=32 time=23ms TTL=64
/// ```
///
/// Looks for lines containing "time=" and extracts the value before "ms"
fn parse_windows_ping(output: &str) -> Result<u64, String> {
    output
        .lines()
        .find(|line| line.contains("time=") && line.contains("ms"))
        .and_then(|line| {
            line.split("time=")
                .nth(1)
                .and_then(|s| s.split("ms").next())
                .and_then(|s| s.trim().parse::<u64>().ok())
        })
        .ok_or_else(|| {
            // Include a snippet of output for debugging
            let preview = output.lines().take(3).collect::<Vec<_>>().join("\n");
            format!(
                "Could not parse ping time from output. Preview:\n{}",
                preview
            )
        })
}

/// macOS ping
///
/// macOS ping command: `ping -c 1 -t <timeout_sec> <address>`
/// The `-t` parameter on macOS uses seconds
fn ping_macos(address: &str, timeout_ms: u64) -> Result<u64, String> {
    let timeout_sec = (timeout_ms / 1000).max(1);
    let output = Command::new("ping")
        .args(["-c", "1", "-t", &timeout_sec.to_string(), address])
        .output()
        .map_err(|e| format!("Failed to execute ping: {}", e))?;

    if !output.status.success() {
        return Err("Ping command failed".to_string());
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_unix_ping(&stdout)
}

/// Linux ping
///
/// Linux ping command: `ping -c 1 -W <timeout_sec> <address>`
/// The `-W` parameter on Linux uses seconds
fn ping_linux(address: &str, timeout_ms: u64) -> Result<u64, String> {
    let timeout_sec = (timeout_ms / 1000).max(1);
    let output = Command::new("ping")
        .args(["-c", "1", "-W", &timeout_sec.to_string(), address])
        .output()
        .map_err(|e| format!("Failed to execute ping: {}", e))?;

    if !output.status.success() {
        return Err("Ping command failed".to_string());
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_unix_ping(&stdout)
}

/// Parse Unix (macOS/Linux) ping output for latency
///
/// Example output (macOS):
/// ```text
/// PING example.com (192.168.1.1): 56 data bytes
/// 64 bytes from 192.168.1.1: icmp_seq=0 ttl=64 time=23.4 ms
/// ```
///
/// Example output (Linux):
/// ```text
/// PING example.com (192.168.1.1) 56(84) bytes of data.
/// 64 bytes from 192.168.1.1: icmp_seq=1 ttl=64 time=23.4 ms
/// ```
///
/// Looks for lines containing "time=" and extracts the numeric value
fn parse_unix_ping(output: &str) -> Result<u64, String> {
    output
        .lines()
        .find(|line| line.contains("time="))
        .and_then(|line| {
            line.split("time=")
                .nth(1)
                .and_then(|s| s.split_whitespace().next())
                .and_then(|s| s.trim().parse::<f64>().ok())
                .map(|ms| ms as u64)
        })
        .ok_or_else(|| {
            // Include a snippet of output for debugging
            let preview = output.lines().take(3).collect::<Vec<_>>().join("\n");
            format!(
                "Could not parse ping time from output. Preview:\n{}",
                preview
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_windows_ping() {
        let output = r#"Pinging 192.168.1.1 with 32 bytes of data:
Reply from 192.168.1.1: bytes=32 time=23ms TTL=64
Reply from 192.168.1.1: bytes=32 time=45ms TTL=64"#;
        assert_eq!(parse_windows_ping(output).unwrap(), 23);
    }

    #[test]
    fn test_parse_windows_ping_failure() {
        let output = "Ping request could not find host";
        assert!(parse_windows_ping(output).is_err());
    }

    #[test]
    fn test_parse_unix_ping_macos() {
        let output = r#"PING example.com (192.168.1.1): 56 data bytes
64 bytes from 192.168.1.1: icmp_seq=0 ttl=64 time=23.4 ms"#;
        assert_eq!(parse_unix_ping(output).unwrap(), 23);
    }

    #[test]
    fn test_parse_unix_ping_linux() {
        let output = r#"PING example.com (192.168.1.1) 56(84) bytes of data.
64 bytes from 192.168.1.1: icmp_seq=1 ttl=64 time=45.6 ms"#;
        assert_eq!(parse_unix_ping(output).unwrap(), 45);
    }

    #[test]
    fn test_parse_unix_ping_failure() {
        let output = "ping: cannot resolve example.com: Unknown host";
        assert!(parse_unix_ping(output).is_err());
    }

    #[test]
    fn test_validate_ping_address_accepts_valid_hosts() {
        assert!(validate_ping_address("127.0.0.1").is_ok());
        assert!(validate_ping_address("example.com").is_ok());
        assert!(validate_ping_address("[::1]").is_ok());
    }

    #[test]
    fn test_validate_ping_address_rejects_invalid_input() {
        assert!(validate_ping_address("").is_err());
        assert!(validate_ping_address("   ").is_err());
        assert!(validate_ping_address("127.0.0.1\n").is_err());
        assert!(validate_ping_address("127.0.0.1 example.com").is_err());
        assert!(validate_ping_address("127.0.0.1 & calc").is_err());
        assert!(validate_ping_address("-c 1").is_err());
        assert!(validate_ping_address("-c").is_err());
        assert!(validate_ping_address("-n").is_err());
        assert!(validate_ping_address("127.0.0.1&whoami").is_err());
        assert!(validate_ping_address("a;b").is_err());
        assert!(validate_ping_address("a|b").is_err());
        assert!(validate_ping_address(&"a".repeat(253)).is_ok());
        assert!(validate_ping_address(&"a".repeat(254)).is_err());
    }

    #[test]
    fn test_normalize_ping_timeout() {
        assert_eq!(normalize_ping_timeout(0), 100);
        assert_eq!(normalize_ping_timeout(100), 100);
        assert_eq!(normalize_ping_timeout(15_000), 15_000);
        assert_eq!(normalize_ping_timeout(999_999), 30_000);
    }

    #[test]
    fn ping_server_rejects_invalid_address_before_spawning() {
        let error = tauri::async_runtime::block_on(ping_server("-c".to_string(), 0, 1_000))
            .expect_err("invalid address must be rejected");
        assert_eq!(error, "Ping address must not start with '-'");
    }
}
