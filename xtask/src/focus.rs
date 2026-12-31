//! Keyboard focus for the clients `cargo xtask bench` starts on Windows.
//!
//! Windows gives focus only to what the program in the foreground starts. A run started from
//! a script, or the second of several runs in a terminal, therefore opens behind the
//! terminal, and the desktop then composes each of its frames, in fullscreen too. On an
//! RTX 4060 Laptop driving its own panel (driver 621.47, 2026-12-31, 2560x1600 fullscreen)
//! that took the 1% low from about 600 to 300 and froze the game for 500 ms in one run of
//! ten, whenever the compositor had to wait for the sleeping integrated GPU.

use std::process::{Child, Command, Stdio};

/// Asks for the focus until the client `PID` first has it, then only counts the half seconds
/// it is without: whoever took it wanted it. Ends with the client. A tap of Alt comes first
/// because Windows lets the program with the last input move the focus.
const SCRIPT: &str = r#"
$ErrorActionPreference = 'SilentlyContinue'
Add-Type @'
using System;
using System.Runtime.InteropServices;
public class Win {
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr window);
    [DllImport("user32.dll")] public static extern void keybd_event(byte key, byte scan, uint flags, UIntPtr extra);
}
'@
$p = Get-Process -Id PID
$had = 0
$lost = 0
while ($p -and -not $p.HasExited) {
    $p.Refresh()
    $w = $p.MainWindowHandle
    if ($w -and $w -ne [IntPtr]::Zero) {
        if ([Win]::GetForegroundWindow() -eq $w) { $had = 1 }
        elseif ($had) { $lost++ }
        else {
            [Win]::keybd_event(0x12, 0, 0, [UIntPtr]::Zero)
            [void][Win]::SetForegroundWindow($w)
            [Win]::keybd_event(0x12, 0, 2, [UIntPtr]::Zero)
        }
    }
    Start-Sleep -Milliseconds $(if ($had) { 500 } else { 100 })
}
"$had $lost"
"#;

/// Watches one client's focus from the outside.
#[derive(Debug)]
pub struct Watch(Option<Child>);

/// What [`Watch`] saw: whether the client ever had the focus, and how many half seconds it
/// was without it afterwards. `None` where that is not known (not on Windows).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Focus(Option<(bool, u32)>);

impl Watch {
    pub fn start(pid: u32) -> Watch {
        Watch(if cfg!(windows) {
            Command::new("powershell.exe")
                .args(["-NoProfile", "-NonInteractive", "-Command"])
                .arg(SCRIPT.replace("PID", &pid.to_string()))
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .ok()
        } else {
            None
        })
    }

    /// Once the client has ended.
    pub fn end(mut self) -> Focus {
        let out = self.0.take().and_then(|c| c.wait_with_output().ok());
        Focus(out.and_then(|o| parse(&String::from_utf8_lossy(&o.stdout))))
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        if let Some(c) = &mut self.0 {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

fn parse(text: &str) -> Option<(bool, u32)> {
    let mut f = text.split_whitespace();
    Some((f.next()? == "1", f.next()?.parse().ok()?))
}

impl Focus {
    /// What to say of a run whose client did not have the focus throughout.
    pub fn warning(self) -> Option<String> {
        let what = match self.0? {
            (true, 0) => return None,
            (true, n) => format!("lost the focus for {:.1} s", f64::from(n) / 2.0),
            (false, _) => "never had the focus".to_owned(),
        };
        Some(format!("{what}: the desktop may have composed its frames"))
    }

    /// For the run's file.
    pub fn json(self) -> serde_json::Value {
        self.0.map_or(
            serde_json::Value::Null,
            |(had, n)| serde_json::json!({ "had": had, "secondsWithout": f64::from(n) / 2.0 }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_without_the_focus_is_told_apart() {
        assert_eq!(Focus(parse("1 0\r\n")).warning(), None);
        assert_eq!(Focus(parse("")).warning(), None);
        let lost = Focus(parse("1 3\r\n")).warning().unwrap();
        assert!(lost.starts_with("lost the focus for 1.5 s"), "{lost}");
        let never = Focus(parse("0 0\r\n")).warning().unwrap();
        assert!(never.starts_with("never had"), "{never}");
        assert_eq!(Focus(None).json(), serde_json::Value::Null);
    }
}
