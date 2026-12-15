//! The browser program as a process: with the player's plain rights, whatever the runner has.
//!
//! Started by a launcher that runs as administrator, the runner is administrator too. Edge
//! started like that starts itself again without those rights and ends, and the pipes to it are
//! lost; and no program that opens the web should have them. So the runner's own token with the
//! rights taken out ([`plain_token`]) is what it is started with then.
//!
//! Nor does it get the runner's environment ([`Environment`]). Windows tells what a program set
//! to "run as administrator" starts about that setting in `__COMPAT_LAYER`, and so on down to
//! whatever those start: a launcher set so reached Edge with it through the game.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;

use windows_sys::Win32::Foundation::{HANDLE, LocalFree, WAIT_OBJECT_0};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, ConvertStringSidToSidW,
};
use windows_sys::Win32::Security::*;
use windows_sys::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
use windows_sys::Win32::System::JobObjects::IsProcessInJob;
use windows_sys::Win32::System::Threading::*;

pub struct Process(OwnedHandle);

fn failed(what: &str) -> String {
    format!("{what}: {}", std::io::Error::last_os_error())
}

fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

fn own_token() -> Result<OwnedHandle, String> {
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: the process's own token, to a local.
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_ASSIGN_PRIMARY | TOKEN_ADJUST_DEFAULT, &mut token) == 0 {
            return Err(failed("the runner's token"));
        }
        Ok(OwnedHandle::from_raw_handle(token))
    }
}

/// Whether the runner has an administrator's rights.
pub fn elevated() -> bool {
    let Ok(token) = own_token() else { return false };
    let (mut is, mut size) = (TOKEN_ELEVATION { TokenIsElevated: 0 }, 0);
    // SAFETY: a local of the size given.
    unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenElevation,
            (&raw mut is).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut size,
        ) != 0
            && is.TokenIsElevated != 0
    }
}

/// Whether the runner is in a job, what it starts then too.
pub fn in_a_job() -> bool {
    let mut is = 0;
    // SAFETY: the process itself and a local.
    unsafe { IsProcessInJob(GetCurrentProcess(), std::ptr::null_mut(), &mut is) != 0 && is != 0 }
}

/// The environment Windows gives a program the player starts: nothing of the launcher's, of
/// Steam's or of the runner's in it.
struct Environment(*mut core::ffi::c_void);

impl Environment {
    fn of(token: &OwnedHandle) -> Result<Environment, String> {
        let mut block = std::ptr::null_mut();
        // SAFETY: a live token and a local; nothing inherited from the runner.
        if unsafe { CreateEnvironmentBlock(&mut block, token.as_raw_handle(), 0) } == 0 {
            return Err(failed("the player's environment"));
        }
        Ok(Environment(block))
    }
}

impl Drop for Environment {
    fn drop(&mut self) {
        // SAFETY: from `CreateEnvironmentBlock`.
        unsafe { DestroyEnvironmentBlock(self.0) };
    }
}

/// What `LocalFree` frees.
struct Local(*mut core::ffi::c_void);

impl Drop for Local {
    fn drop(&mut self) {
        // SAFETY: from a call that says to free it so.
        unsafe { LocalFree(self.0) };
    }
}

/// The runner's token as Windows gives it to a program not run as administrator: the
/// administrators' group only to deny, the privileges gone, the integrity medium, and what it
/// makes the player's own.
fn plain_token() -> Result<OwnedHandle, String> {
    let own = own_token()?;
    // SAFETY: handles and buffers made here, each call's sizes those of what it is given.
    unsafe {
        let mut plain: HANDLE = std::ptr::null_mut();
        if CreateRestrictedToken(
            own.as_raw_handle(),
            LUA_TOKEN,
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
            &mut plain,
        ) == 0
        {
            return Err(failed("a token without the rights"));
        }
        let plain = OwnedHandle::from_raw_handle(plain);
        let token = plain.as_raw_handle();
        let set = |class, info: *const core::ffi::c_void, size: usize, what: &str| {
            if SetTokenInformation(token, class, info, size as u32) == 0 { Err(failed(what)) } else { Ok(()) }
        };

        let mut user = [0u64; 32];
        let mut size = 0;
        if GetTokenInformation(token, TokenUser, user.as_mut_ptr().cast(), size_of_val(&user) as u32, &mut size) == 0 {
            return Err(failed("the player's name in the token"));
        }
        let user = (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        let owner = TOKEN_OWNER { Owner: user };
        set(TokenOwner, (&raw const owner).cast(), size_of::<TOKEN_OWNER>(), "the token's owner")?;

        let mut name = std::ptr::null_mut();
        if ConvertSidToStringSidW(user, &mut name) == 0 {
            return Err(failed("the player's name as text"));
        }
        let _name = Local(name.cast());
        let len = (0..).take_while(|&i| *name.add(i) != 0).count();
        let name = String::from_utf16_lossy(std::slice::from_raw_parts(name, len));
        let rights = wide(format!("D:(A;;GA;;;{name})(A;;GA;;;SY)"));
        let mut descriptor = std::ptr::null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(rights.as_ptr(), 1, &mut descriptor, std::ptr::null_mut()) == 0 {
            return Err(failed("the token's rights to what it makes"));
        }
        let _descriptor = Local(descriptor);
        let (mut there, mut acl, mut by_default) = (0, std::ptr::null_mut(), 0);
        if GetSecurityDescriptorDacl(descriptor, &mut there, &mut acl, &mut by_default) == 0 || there == 0 {
            return Err(failed("the token's rights to what it makes"));
        }
        let acl = TOKEN_DEFAULT_DACL { DefaultDacl: acl };
        set(TokenDefaultDacl, (&raw const acl).cast(), size_of::<TOKEN_DEFAULT_DACL>(), "the token's rights to what it makes")?;

        // Medium, what programs of the player's have.
        const INTEGRITY: u32 = 0x20;
        let mut medium = std::ptr::null_mut();
        if ConvertStringSidToSidW(wide("S-1-16-8192").as_ptr(), &mut medium) == 0 {
            return Err(failed("the medium integrity level"));
        }
        let _medium = Local(medium);
        let label = TOKEN_MANDATORY_LABEL { Label: SID_AND_ATTRIBUTES { Sid: medium, Attributes: INTEGRITY } };
        set(
            TokenIntegrityLevel,
            (&raw const label).cast(),
            size_of::<TOKEN_MANDATORY_LABEL>() + GetLengthSid(medium) as usize,
            "the token's integrity level",
        )?;
        Ok(plain)
    }
}

/// `args` as the one line a program gets them in, those with a space in quotes. (None of ours has a quote or
/// ends in a backslash.)
fn line(program: &Path, args: &[String]) -> Vec<u16> {
    let mut line = format!("\"{}\"", program.display());
    for a in args {
        line.push_str(&if a.contains(' ') { format!(" \"{a}\"") } else { format!(" {a}") });
    }
    wide(line)
}

impl Process {
    /// Starts `program` below the game's priority, with the handles marked for it; `plainly`:
    /// with the administrator's rights taken out. Its environment is the player's, not the runner's.
    pub fn start(program: &Path, args: &[String], plainly: bool) -> Result<Process, String> {
        let token = if plainly { plain_token()? } else { own_token()? };
        let environment = Environment::of(&token)?;
        let mut line = line(program, args);
        let startup = STARTUPINFOW { cb: size_of::<STARTUPINFOW>() as u32, ..Default::default() };
        let mut made = PROCESS_INFORMATION::default();
        // SAFETY: ended strings and locals; the handles made are taken over here.
        unsafe {
            if CreateProcessAsUserW(
                token.as_raw_handle(),
                wide(program).as_ptr(),
                line.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
                BELOW_NORMAL_PRIORITY_CLASS | CREATE_UNICODE_ENVIRONMENT,
                environment.0,
                std::ptr::null(),
                &startup,
                &mut made,
            ) == 0
            {
                return Err(failed(&program.display().to_string()));
            }
            drop(OwnedHandle::from_raw_handle(made.hThread));
            Ok(Process(OwnedHandle::from_raw_handle(made.hProcess)))
        }
    }

    /// What it ended with, when it has ended or does within `ms`.
    pub fn ended(&self, ms: u32) -> Option<u32> {
        let mut code = 0;
        // SAFETY: a live process handle.
        unsafe {
            (WaitForSingleObject(self.0.as_raw_handle(), ms) == WAIT_OBJECT_0 && GetExitCodeProcess(self.0.as_raw_handle(), &mut code) != 0)
                .then_some(code)
        }
    }

    pub fn kill(&self) {
        // SAFETY: a live process handle of a program started here.
        unsafe { TerminateProcess(self.0.as_raw_handle(), 1) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_without_the_rights_starts_a_program() {
        let cmd = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join(r"System32\cmd.exe");
        let p = Process::start(&cmd, &["/d".into(), "/c".into(), "exit".into(), "7".into()], true).unwrap();
        assert_eq!(p.ended(10_000), Some(7));
        // Nothing of the runner's environment (cargo's, here) reaches it.
        assert!(std::env::var_os("CARGO_MANIFEST_DIR").is_some());
        let args = ["/d", "/c", "if", "defined", "CARGO_MANIFEST_DIR", "exit", "3"].map(String::from);
        assert_eq!(Process::start(&cmd, &args, true).unwrap().ended(10_000), Some(0));
        let token = plain_token().unwrap();
        let (mut is, mut size) = (TOKEN_ELEVATION { TokenIsElevated: 1 }, 0);
        // SAFETY: a local of the size given.
        let ok = unsafe { GetTokenInformation(token.as_raw_handle(), TokenElevation, (&raw mut is).cast(), 4, &mut size) };
        assert!(ok != 0 && is.TokenIsElevated == 0);
    }
}
