use super::{
    parse_windows_apps_use_light_theme, proxy_timeout_ms, validate_proxy_url,
    windows_theme_from_use_light,
};

#[test]
fn windows_theme_from_use_light_maps_values_and_rejects_none() {
    assert_eq!(windows_theme_from_use_light(Some(true)), Ok("light"));
    assert_eq!(windows_theme_from_use_light(Some(false)), Ok("dark"));
    assert!(windows_theme_from_use_light(None).is_err());
}

#[test]
fn parse_windows_apps_use_light_theme_detects_dark_and_light() {
    let dark_output = "\r\nHKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize\r\n    AppsUseLightTheme    REG_DWORD    0x0\r\n";
    assert_eq!(parse_windows_apps_use_light_theme(dark_output), Some(false));

    let light_output = "\r\nHKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize\r\n    AppsUseLightTheme    REG_DWORD    0x1\r\n";
    assert_eq!(parse_windows_apps_use_light_theme(light_output), Some(true));

    let uppercase_light_output = "\r\nHKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize\r\n    AppsUseLightTheme    REG_DWORD    0X1\r\n";
    assert_eq!(
        parse_windows_apps_use_light_theme(uppercase_light_output),
        Some(true)
    );
}

#[test]
fn parse_windows_apps_use_light_theme_rejects_empty_and_garbage() {
    assert_eq!(parse_windows_apps_use_light_theme(""), None);
    assert_eq!(
        parse_windows_apps_use_light_theme(
            "ERROR: The system was unable to find the specified registry key or value."
        ),
        None
    );
    assert_eq!(
        parse_windows_apps_use_light_theme("    AppsUseLightTheme    REG_DWORD    0x2"),
        None
    );
}

#[test]
fn proxy_timeout_ms_defaults_and_clamps() {
    assert_eq!(proxy_timeout_ms(None), 30_000);
    assert_eq!(proxy_timeout_ms(Some(0)), 1);
    assert_eq!(proxy_timeout_ms(Some(1)), 1);
    assert_eq!(proxy_timeout_ms(Some(15_000)), 15_000);
    assert_eq!(proxy_timeout_ms(Some(120_000)), 120_000);
    assert_eq!(proxy_timeout_ms(Some(999_999)), 120_000);
}

#[test]
fn validate_proxy_url_rejects_unsupported_schemes() {
    for (url, scheme) in [
        ("file:///C:/secret.txt", "file"),
        ("javascript:alert(1)", "javascript"),
        ("ftp://example.com/file.txt", "ftp"),
    ] {
        let error = validate_proxy_url(url).expect_err("scheme must be rejected");
        assert_eq!(error, format!("Unsupported URL scheme: {}", scheme));
    }
}

#[test]
fn validate_proxy_url_accepts_http_and_https() {
    assert!(validate_proxy_url("http://127.0.0.1:8080/data").is_ok());
    assert!(validate_proxy_url("https://example.com/data").is_ok());
}
