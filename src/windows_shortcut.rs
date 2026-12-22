//! Synchronous MSI finish-page action. Never start the proxy or take its instance lock.
use anyhow::{Result, ensure};
use std::{
    ffi::OsString,
    io::ErrorKind,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoTaskMemFree, CoUninitialize, IPersistFile,
        },
        UI::{
            Shell::{
                FOLDERID_Desktop, FOLDERID_PublicDesktop, IShellLinkW, KF_FLAG_DONT_VERIFY,
                SHGetKnownFolderPath, ShellLink,
            },
            WindowsAndMessaging::{IDRETRY, MB_ICONWARNING, MB_RETRYCANCEL, MessageBoxW},
        },
    },
    core::{GUID, HSTRING, Interface, w},
};

const NAME: &str = "Copilot Proxy.lnk";

pub fn create_from_installer() {
    while let Err(error) = create() {
        let message = HSTRING::from(format!(
            "Copilot Proxy is installed, but the desktop shortcut could not be created.\n\n{error}\n\nRetry or cancel to finish without a shortcut."
        ));
        // SAFETY: Both strings remain valid throughout the modal call.
        let choice = unsafe {
            MessageBoxW(
                None,
                &message,
                w!("Copilot Proxy Setup"),
                MB_ICONWARNING | MB_RETRYCANCEL,
            )
        };
        if choice != IDRETRY {
            break;
        }
    }
}

fn desktop(id: &GUID) -> Result<PathBuf> {
    // SAFETY: Copy the Shell's terminated UTF-16 path before freeing it.
    unsafe {
        let raw = SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY, None)?;
        let path = OsString::from_wide(raw.as_wide());
        CoTaskMemFree(Some(raw.as_ptr().cast()));
        Ok(path.into())
    }
}

fn create() -> Result<()> {
    let user = desktop(&FOLDERID_Desktop)?;
    let public = desktop(&FOLDERID_PublicDesktop)?;
    create_if_missing(&user, &public)
}

fn create_if_missing(user: &Path, public: &Path) -> Result<()> {
    let destination = user.join(NAME);
    if destination.try_exists()? || public.join(NAME).try_exists()? {
        return Ok(());
    }

    // Save beside the destination so a concurrent creator can never be overwritten.
    let temp = tempfile::Builder::new()
        .suffix(".lnk")
        .tempfile_in(user)?
        .into_temp_path();
    let exe = std::env::current_exe()?;
    // SAFETY: Each string lives through its call and the link belongs to this apartment.
    with_shell_link(|link| unsafe {
        link.SetPath(&HSTRING::from(exe.as_path()))?;
        if let Some(dir) = exe.parent() {
            link.SetWorkingDirectory(&HSTRING::from(dir))?;
        }
        link.cast::<IPersistFile>()?
            .Save(&HSTRING::from(&*temp), true)?;
        Ok(())
    })?;
    if let Err(error) = temp.persist_noclobber(&destination)
        && error.error.kind() != ErrorKind::AlreadyExists
    {
        return Err(error.into());
    }
    ensure!(destination.is_file(), "The shortcut was not saved.");
    Ok(())
}

fn with_shell_link(action: impl FnOnce(&IShellLinkW) -> Result<()>) -> Result<()> {
    // SAFETY: Create and release the Shell link on this thread before balancing CoInitializeEx.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let result = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
            .map_err(anyhow::Error::from)
            .and_then(|link| action(&link));
        CoUninitialize();
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use windows::Win32::System::Com::STGM_READ;

    #[test]
    fn creates_a_link_to_this_executable_on_the_user_desktop() -> Result<()> {
        let user = tempfile::tempdir()?;
        let public = tempfile::tempdir()?;
        create_if_missing(user.path(), public.path())?;
        assert!(!public.path().join(NAME).exists());

        let path = user.path().join(NAME);
        let mut target = [0u16; 32768];
        // SAFETY: Load the saved file and use the supplied slice as the output buffer.
        with_shell_link(|link| unsafe {
            link.cast::<IPersistFile>()?
                .Load(&HSTRING::from(path.as_path()), STGM_READ)?;
            link.GetPath(&mut target, std::ptr::null_mut(), 0)?;
            Ok(())
        })?;
        let len = target.iter().position(|&c| c == 0).unwrap();
        let target = PathBuf::from(OsString::from_wide(&target[..len]));
        assert_eq!(
            target.canonicalize()?,
            std::env::current_exe()?.canonicalize()?
        );
        Ok(())
    }

    #[test]
    fn leaves_existing_user_and_public_shortcuts_alone() -> Result<()> {
        let user = tempfile::tempdir()?;
        let public = tempfile::tempdir()?;
        let shared = public.path().join(NAME);
        let personal = user.path().join(NAME);
        fs::write(&shared, b"shared")?;
        create_if_missing(user.path(), public.path())?;
        assert!(!personal.exists());
        assert_eq!(fs::read(&shared)?, b"shared");

        fs::remove_file(shared)?;
        fs::write(&personal, b"personal")?;
        create_if_missing(user.path(), public.path())?;
        assert_eq!(fs::read(personal)?, b"personal");
        Ok(())
    }
}
