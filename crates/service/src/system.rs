//! Directories of a service and their permissions.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt as _;
use std::os::windows::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context as _, bail};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::UI::Shell::{
    FOLDERID_ProgramData, FOLDERID_ProgramFiles, FOLDERID_System, KF_FLAG_DEFAULT,
    SHGetKnownFolderPath,
};
use windows_sys::core::GUID;

const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
// Well-known SIDs, whose names are localized.
const SYSTEM: &str = "*S-1-5-18";
const ADMINISTRATORS: &str = "*S-1-5-32-544";
const USERS: &str = "*S-1-5-32-545";

/// Asks Windows for a folder. An elevated process must not take these from
/// the environment, which the user can change.
fn known_folder(id: &GUID) -> anyhow::Result<PathBuf> {
    let mut raw = std::ptr::null_mut();
    // SAFETY: `id` and `raw` are valid for the call. The result is a
    // nul-terminated string that the caller frees, also after a failure.
    unsafe {
        let status =
            SHGetKnownFolderPath(id, KF_FLAG_DEFAULT as u32, std::ptr::null_mut(), &mut raw);
        let path = (status >= 0 && !raw.is_null()).then(|| {
            let length = (0..).take_while(|&i| *raw.add(i) != 0).count();
            PathBuf::from(OsString::from_wide(std::slice::from_raw_parts(raw, length)))
        });
        CoTaskMemFree(raw.cast());
        path.with_context(|| format!("asking Windows for a system folder (0x{status:08x})"))
    }
}

/// Where the files of one service are.
pub struct ServicePaths {
    /// `%ProgramFiles%\molcajete\<service>`: what the service executes.
    pub program: PathBuf,
    /// `%ProgramData%\molcajete`.
    data_root: PathBuf,
    /// `%ProgramData%\molcajete\<service>`: its configuration.
    pub home: PathBuf,
    /// Working directory, which relative paths in the configuration mean.
    pub data: PathBuf,
    pub logs: PathBuf,
}

impl ServicePaths {
    pub fn new(name: &str) -> anyhow::Result<Self> {
        let data_root = known_folder(&FOLDERID_ProgramData)?.join("molcajete");
        let home = data_root.join(name);
        Ok(Self {
            program: known_folder(&FOLDERID_ProgramFiles)?
                .join("molcajete")
                .join(name),
            data: home.join("data"),
            logs: home.join("logs"),
            home,
            data_root,
        })
    }

    /// Creates the directories so that only administrators can change the
    /// configuration, and the service can write its data and logs. Any user
    /// can create folders in `%ProgramData%`, so the owner and permissions
    /// of what is already there are replaced.
    pub fn secure(&self, service: &str) -> anyhow::Result<()> {
        let account = format!("NT SERVICE\\{service}");
        for dir in [&self.data_root, &self.home, &self.data, &self.logs] {
            match std::fs::create_dir(dir) {
                Err(err) if err.kind() != std::io::ErrorKind::AlreadyExists => {
                    return Err(err).with_context(|| format!("creating {}", dir.display()));
                }
                _ => {}
            }
            let metadata = std::fs::symlink_metadata(dir)?;
            if !metadata.is_dir() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            {
                bail!("{} is not a plain directory", dir.display());
            }
            // Before going deeper, so nobody else can replace the children.
            icacls(dir, &["/setowner", ADMINISTRATORS])?;
            let system = format!("{SYSTEM}:(OI)(CI)F");
            let administrators = format!("{ADMINISTRATORS}:(OI)(CI)F");
            let access = if dir == &self.data_root {
                format!("{USERS}:(OI)(CI)RX")
            } else if dir == &self.home {
                format!("{account}:(OI)(CI)RX")
            } else {
                format!("{account}:(OI)(CI)M")
            };
            // `/reset` drops explicit entries, `/inheritance:r` the inherited.
            icacls(dir, &["/reset"])?;
            icacls(
                dir,
                &[
                    "/inheritance:r",
                    "/grant:r",
                    &system,
                    &administrators,
                    &access,
                ],
            )?;
        }
        Ok(())
    }

    /// Gives a file in the service's directory the permissions of its folder.
    pub fn secure_file(&self, file: &Path) -> anyhow::Result<()> {
        icacls(file, &["/setowner", ADMINISTRATORS])?;
        icacls(file, &["/reset"])
    }
}

fn icacls(path: &Path, args: &[&str]) -> anyhow::Result<()> {
    let output = Command::new(known_folder(&FOLDERID_System)?.join("icacls.exe"))
        .arg(path)
        .args(args)
        .output()
        .context("running icacls")?;
    if !output.status.success() {
        bail!(
            "setting the permissions of {}: {}",
            path.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(())
}
