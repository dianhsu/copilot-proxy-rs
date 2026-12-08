//! Hand off a verified update to Windows Installer, not to an asynchronous shell-open task.
use std::{
    ffi::OsString,
    io,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    process::Command,
};
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;

fn installer_command(package: &Path) -> io::Result<Command> {
    if !package
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("msi"))
        || !package.is_file()
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "找不到 MSI 安装包",
        ));
    }
    let mut buffer = vec![0u16; 32768];
    // SAFETY: the OS writes at most buffer.len() wide characters.
    let len = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    if len == 0 {
        return Err(io::Error::last_os_error());
    }
    if len >= buffer.len() {
        return Err(io::Error::other("无法读取 Windows 系统目录"));
    }
    let system = PathBuf::from(OsString::from_wide(&buffer[..len]));
    let mut command = Command::new(system.join("msiexec.exe"));
    command
        .arg("/i")
        .arg(std::path::absolute(package)?)
        .arg("/norestart")
        .arg("COPILOTPROXY_REOPEN=1");
    Ok(command)
}

pub fn launch(package: &Path) -> io::Result<()> {
    // Do not wait: the installer needs this executable to exit before replacing it.
    installer_command(package)?.spawn()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn launches_system_installer_with_one_package_argument() {
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("代理 update.msi");
        assert!(installer_command(&package).is_err());
        std::fs::write(&package, []).unwrap();
        let cmd = installer_command(&package).unwrap();
        assert!(Path::new(cmd.get_program()).is_absolute());
        assert!(Path::new(cmd.get_program()).ends_with("msiexec.exe"));
        let args: Vec<_> = cmd.get_args().collect();
        assert_eq!(
            args,
            [
                std::ffi::OsStr::new("/i"),
                package.as_os_str(),
                std::ffi::OsStr::new("/norestart"),
                std::ffi::OsStr::new("COPILOTPROXY_REOPEN=1")
            ]
        );
    }
}
