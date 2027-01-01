//! Starting other programs from an app that has no console of its own.
use std::ffi::OsStr;
use std::process::Command;

/// A command that runs without a window. Windows gives every console program
/// started by a windowed app a new, visible console unless told not to, so
/// start FFmpeg and everything else through this.
pub fn hidden(program: impl AsRef<OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// The test runner's own console may be hidden, and a program that shares
    /// it would be hidden too. So also check that it was given one to itself.
    #[test]
    fn a_hidden_program_has_its_own_console_without_a_window() {
        const ASK: &str = "Add-Type -Name W -Namespace N -MemberDefinition '\
             [DllImport(\"kernel32.dll\")] public static extern System.IntPtr GetConsoleWindow(); \
             [DllImport(\"kernel32.dll\")] public static extern uint GetConsoleProcessList(uint[] ids, uint size);'; \
             $ids = New-Object uint32[] 16; \
             \"window $([N.W]::GetConsoleWindow()) programs $([N.W]::GetConsoleProcessList($ids, 16))\"";

        let answer = hidden("powershell").args(["-NoProfile", "-Command", ASK]).output().unwrap();

        assert_eq!(String::from_utf8_lossy(&answer.stdout).trim(), "window 0 programs 1");
    }
}
