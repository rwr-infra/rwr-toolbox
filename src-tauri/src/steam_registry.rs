//! Read-only Windows registry access used by Steam discovery and RWR
//! install detection.
//!
//! Production code reads through `windows-registry` (Win32 API, no `reg.exe`
//! subprocess). Tests inject their own [`RegistryReader`].

/// Registry hive to read a value from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hive {
    Hkcu,
    Hklm,
}

/// Registry view for WOW64 redirection.
///
/// `Default` leaves the view untouched (native process view); `View32` and
/// `View64` request the 32-bit or 64-bit view explicitly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegView {
    Default,
    View32,
    View64,
}

/// Minimal read-only string access to the Windows registry.
pub trait RegistryReader {
    fn read_string(&self, hive: Hive, view: RegView, key: &str, value: &str) -> Option<String>;
}

/// Registry reader for the current platform. Non-Windows platforms have no
/// registry and always return `None`.
pub fn platform_registry() -> &'static dyn RegistryReader {
    #[cfg(windows)]
    {
        &WindowsRegistry
    }
    #[cfg(not(windows))]
    {
        &NoopRegistry
    }
}

#[cfg(not(windows))]
struct NoopRegistry;

#[cfg(not(windows))]
impl RegistryReader for NoopRegistry {
    fn read_string(&self, _hive: Hive, _view: RegView, _key: &str, _value: &str) -> Option<String> {
        None
    }
}

#[cfg(windows)]
struct WindowsRegistry;

#[cfg(windows)]
impl RegistryReader for WindowsRegistry {
    fn read_string(&self, hive: Hive, view: RegView, key: &str, value: &str) -> Option<String> {
        use windows_registry::{Key, OpenOptions, CURRENT_USER, LOCAL_MACHINE};

        const KEY_WOW64_64KEY: u32 = 0x0100;
        const KEY_WOW64_32KEY: u32 = 0x0200;

        let base: &Key = match hive {
            Hive::Hkcu => CURRENT_USER,
            Hive::Hklm => LOCAL_MACHINE,
        };
        let mut options: OpenOptions<'_> = base.options();
        options.read();
        match view {
            RegView::Default => {}
            RegView::View32 => {
                options.access(KEY_WOW64_32KEY);
            }
            RegView::View64 => {
                options.access(KEY_WOW64_64KEY);
            }
        }
        let opened = options.open(key).ok()?;
        opened.get_string(value).ok()
    }
}
