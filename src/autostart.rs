//! Per-user login autostart management across macOS, Windows, and Linux.
use anyhow::{Context, Result};
#[cfg(not(windows))]
use std::path::Path;
use std::path::PathBuf;

pub const AUTOSTART_ARG: &str = "--autostart";
#[cfg(any(target_os = "macos", test))]
const MACOS_LABEL: &str = "io.dianhsu.copilot-proxy-gpui";
#[cfg(any(windows, test))]
const WINDOWS_VALUE_NAME: &str = "Copilot Proxy";
#[cfg(any(target_os = "linux", test))]
const LINUX_DESKTOP_FILE: &str = "copilot-proxy.desktop";

fn current_exe() -> Result<PathBuf> {
    let exe = std::env::current_exe().context("无法确定当前程序路径")?;
    Ok(std::fs::canonicalize(&exe).unwrap_or(exe))
}

#[cfg(any(target_os = "macos", test))]
fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(any(target_os = "macos", test))]
fn macos_plist_content(exe: &Path) -> String {
    let program = xml_escape(&exe.to_string_lossy());
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{MACOS_LABEL}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{program}</string>
        <string>{AUTOSTART_ARG}</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>ProcessType</key>
    <string>Interactive</string>
</dict>
</plist>
"#
    )
}

#[cfg(any(target_os = "macos", test))]
fn macos_plist_path(home: &Path) -> PathBuf {
    home.join("Library")
        .join("LaunchAgents")
        .join(format!("{MACOS_LABEL}.plist"))
}

#[cfg(any(windows, test))]
fn windows_run_value(exe: &Path) -> String {
    format!("\"{}\" {AUTOSTART_ARG}", exe.to_string_lossy())
}

#[cfg(any(target_os = "linux", test))]
fn linux_exec_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' | '"' | '`' | '$' => {
                out.push('\\');
                out.push(ch);
            }
            '%' => out.push_str("%%"),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

#[cfg(any(target_os = "linux", test))]
fn linux_desktop_content(exe: &Path) -> String {
    let exec = linux_exec_escape(&exe.to_string_lossy());
    format!(
        "[Desktop Entry]\nType=Application\nName=Copilot Proxy\nName[zh_CN]=Copilot 本地代理\nExec={exec} {AUTOSTART_ARG}\nIcon=network-server\nTerminal=false\nCategories=Network;Utility;\nX-GNOME-Autostart-enabled=true\n"
    )
}

#[cfg(any(target_os = "linux", test))]
fn linux_desktop_path(config_dir: &Path) -> PathBuf {
    config_dir.join("autostart").join(LINUX_DESKTOP_FILE)
}

#[cfg(not(windows))]
fn write_file_atomically(path: &Path, content: &str) -> Result<()> {
    let parent = path.parent().context("无效的自启动路径")?;
    std::fs::create_dir_all(parent)
        .with_context(|| format!("无法创建目录 {}", parent.display()))?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    std::io::Write::write_all(&mut tmp, content.as_bytes())?;
    std::io::Write::flush(&mut tmp)?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

#[cfg(not(windows))]
fn remove_file_if_exists(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;

    fn plist_path() -> Result<PathBuf> {
        let base = directories::BaseDirs::new().context("无法确定用户主目录")?;
        Ok(macos_plist_path(base.home_dir()))
    }

    pub fn is_enabled() -> bool {
        plist_path().map(|p| p.is_file()).unwrap_or(false)
    }

    pub fn set_enabled(enabled: bool) -> Result<()> {
        let path = plist_path()?;
        if enabled {
            let exe = current_exe()?;
            write_file_atomically(&path, &macos_plist_content(&exe))
                .context("无法写入 macOS 启动项配置")?;
        } else {
            remove_file_if_exists(&path).context("无法移除 macOS 启动项配置")?;
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;

    fn desktop_path() -> Result<PathBuf> {
        let base = directories::BaseDirs::new().context("无法确定用户配置目录")?;
        Ok(linux_desktop_path(base.config_dir()))
    }

    pub fn is_enabled() -> bool {
        desktop_path().map(|p| p.is_file()).unwrap_or(false)
    }

    pub fn set_enabled(enabled: bool) -> Result<()> {
        let path = desktop_path()?;
        if enabled {
            let exe = current_exe()?;
            write_file_atomically(&path, &linux_desktop_content(&exe))
                .context("无法写入 Linux 自启动配置")?;
        } else {
            remove_file_if_exists(&path).context("无法移除 Linux 自启动配置")?;
        }
        Ok(())
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS},
        System::Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ, RegCloseKey,
            RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
        },
    };

    const RUN_SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";

    fn wide_nul(s: &str) -> Vec<u16> {
        std::ffi::OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    struct RegKey(HKEY);
    impl Drop for RegKey {
        fn drop(&mut self) {
            // SAFETY: self.0 was returned by RegOpenKeyExW.
            unsafe {
                RegCloseKey(self.0);
            }
        }
    }

    fn open_run_key(access: u32) -> std::result::Result<RegKey, u32> {
        let subkey = wide_nul(RUN_SUBKEY);
        let mut hkey: HKEY = std::ptr::null_mut();
        // SAFETY: subkey is NUL-terminated UTF-16 and hkey is a valid out-pointer.
        let status =
            unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, access, &mut hkey) };
        if status == ERROR_SUCCESS {
            Ok(RegKey(hkey))
        } else {
            Err(status)
        }
    }

    pub fn is_enabled() -> bool {
        let Ok(key) = open_run_key(KEY_QUERY_VALUE) else {
            return false;
        };
        let name = wide_nul(WINDOWS_VALUE_NAME);
        // SAFETY: key.0 is open and name is NUL-terminated UTF-16.
        let status = unsafe {
            RegQueryValueExW(
                key.0,
                name.as_ptr(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        status == ERROR_SUCCESS
    }

    pub fn set_enabled(enabled: bool) -> Result<()> {
        let key = open_run_key(KEY_SET_VALUE)
            .map_err(|code| anyhow::anyhow!("无法打开 Windows 启动项注册表（错误码 {code}）"))?;
        let name = wide_nul(WINDOWS_VALUE_NAME);
        if enabled {
            let exe = current_exe()?;
            let data = wide_nul(&windows_run_value(&exe));
            let byte_len = u32::try_from(data.len() * 2).context("启动项路径过长")?;
            // SAFETY: key.0 is open for KEY_SET_VALUE; name and data are NUL-terminated UTF-16.
            let status = unsafe {
                RegSetValueExW(
                    key.0,
                    name.as_ptr(),
                    0,
                    REG_SZ,
                    data.as_ptr().cast::<u8>(),
                    byte_len,
                )
            };
            anyhow::ensure!(
                status == ERROR_SUCCESS,
                "无法写入 Windows 开机启动项（错误码 {status}）"
            );
        } else {
            // SAFETY: key.0 is open for KEY_SET_VALUE and name is NUL-terminated UTF-16.
            let status = unsafe { RegDeleteValueW(key.0, name.as_ptr()) };
            anyhow::ensure!(
                status == ERROR_SUCCESS || status == ERROR_FILE_NOT_FOUND,
                "无法移除 Windows 开机启动项（错误码 {status}）"
            );
        }
        Ok(())
    }
}

pub fn is_enabled() -> bool {
    platform::is_enabled()
}

pub fn set_enabled(enabled: bool) -> Result<()> {
    platform::set_enabled(enabled)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn formats_macos_launch_agent_plist_with_xml_escaping() {
        let exe = Path::new("/Applications/Copilot & Proxy.app/Contents/MacOS/CopilotProxy");
        let plist = macos_plist_content(exe);
        assert!(plist.contains("<string>io.dianhsu.copilot-proxy-gpui</string>"));
        assert!(plist.contains(
            "<string>/Applications/Copilot &amp; Proxy.app/Contents/MacOS/CopilotProxy</string>"
        ));
        assert!(plist.contains("<string>--autostart</string>"));
        assert!(plist.contains("<key>RunAtLoad</key>\n    <true/>"));
        assert_eq!(
            macos_plist_path(Path::new("/Users/test")),
            PathBuf::from("/Users/test/Library/LaunchAgents/io.dianhsu.copilot-proxy-gpui.plist")
        );
    }

    #[test]
    fn formats_windows_run_command_with_quotes_and_flag() {
        let exe = Path::new(r"C:\Program Files\Copilot Proxy\copilot-proxy-rs.exe");
        assert_eq!(
            windows_run_value(exe),
            r#""C:\Program Files\Copilot Proxy\copilot-proxy-rs.exe" --autostart"#
        );
        assert_eq!(WINDOWS_VALUE_NAME, "Copilot Proxy");
    }

    #[test]
    fn formats_linux_desktop_entry_with_escaping() {
        let exe = Path::new("/opt/copilot $100%/copilot-proxy-rs");
        let desktop = linux_desktop_content(exe);
        assert!(desktop.contains("Exec=\"/opt/copilot \\$100%%/copilot-proxy-rs\" --autostart"));
        assert!(desktop.contains("X-GNOME-Autostart-enabled=true"));
        assert_eq!(
            linux_desktop_path(Path::new("/home/test/.config")),
            PathBuf::from("/home/test/.config/autostart/copilot-proxy.desktop")
        );
    }

    #[test]
    fn writes_and_removes_autostart_file_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let path = macos_plist_path(dir.path());
        assert!(!path.exists());
        write_file_atomically(&path, &macos_plist_content(Path::new("/usr/bin/app"))).unwrap();
        assert!(path.is_file());
        remove_file_if_exists(&path).unwrap();
        assert!(!path.exists());
        remove_file_if_exists(&path).unwrap();
    }
}
