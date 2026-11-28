//! Power assertion, subprocess backends, and AC-power detection for keep-awake.
//!
//! Shared by `mesimon-tui` (`caffeine_watch`, while agents work or their tasks
//! run) and `mesimon-daemon` (`remote_awake`, on AC power for 15 minutes after
//! interactive Remote Control use).
//!
//! macOS uses a process-owned IOKit `PreventUserIdleSystemSleep` assertion; the
//! display and closed-lid (without external display) behavior are unaffected.
//! Linux uses `systemd-inhibit --what=idle:sleep` wrapped around `cat` on a
//! stdin pipe so closing our end releases the lock even after SIGKILL or exec.
//! The sleep lock can also block explicit suspend requests, subject to the
//! desktop's override policy.
//!
//! `MESIMON_CAFFEINATE=off` disables every backend (both agent and Remote
//! Control holds). `windows` opts into the unverified WSL bridge. `caffeinate`
//! (including an absolute path) wraps `cat` so closing our stdin pipe ends the
//! assertion even after SIGKILL or exec. Other values name custom programs:
//! they MUST hold only while stdin is open and release on EOF, including any
//! children they create.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

/// Where WSL's PATH usually has PowerShell, for the case where interop is on
/// but the System32 directory is not on PATH.
pub const WSL_POWERSHELL: &str = "/mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe";

/// What the TUI's agent hold is called where the OS lists it (`pmset -g
/// assertions`, `systemd-inhibit --list`).
pub const AGENT_WHY: &str = "mesimon: an agent is working";

/// What a paired board's daemon Remote Control hold is called where the OS
/// lists it. Kept well under macOS IOKit's 128-character assertion name cap
/// and scrubbed of control characters.
pub fn remote_why(board_name: &str) -> String {
    let clean = mesimon_core::text::scrub_text(board_name);
    let trimmed = clean.trim();
    if trimmed.is_empty() {
        return "mesimon: Remote Control".to_string();
    }
    let short = mesimon_core::text::cap_bytes(trimmed, 72);
    format!("mesimon: Remote Control ({short})")
}

/// The longest the WSL bridge holds before releasing on its own, in
/// milliseconds — the cap that bounds the one rung whose death we cannot
/// guarantee from here. Four hours: longer than any turn, shorter than a
/// night.
const WSL_MAX_HOLD_MS: u64 = 4 * 60 * 60 * 1000;

/// `/proc/version` names Microsoft under WSL — `doctor` and `opener`'s rule.
pub fn is_wsl() -> bool {
    cfg!(target_os = "linux")
        && std::fs::read_to_string("/proc/version")
            .is_ok_and(|v| v.to_ascii_lowercase().contains("microsoft"))
}

/// Find an executable file on `PATH`.
pub fn which_on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|cand| std::fs::metadata(cand).is_ok_and(|m| m.is_file()))
}

/// Host power source as seen for AC-gated Remote Control keep-awake.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerSource {
    /// Plugged into AC / mains power (with a battery present).
    Ac,
    /// No internal battery detected (desktop Mac, Linux desktop, server).
    Desktop,
    /// Running on battery or UPS power.
    Battery,
    /// Unable to determine power source — fails closed for AC-only holds.
    Unknown,
}

impl PowerSource {
    /// Whether an AC-gated hold is permitted right now.
    pub fn allows_ac_hold(self) -> bool {
        matches!(self, PowerSource::Ac | PowerSource::Desktop)
    }

    /// Short description for `mesimon doctor`.
    pub fn label(self) -> &'static str {
        match self {
            PowerSource::Ac => "AC power",
            PowerSource::Desktop => "AC power (no battery)",
            PowerSource::Battery => "battery",
            PowerSource::Unknown => "unknown",
        }
    }
}

/// Probe the current host power source.
///
/// `MESIMON_POWER_SOURCE` (`ac` | `desktop` | `battery` | `unknown`) overrides
/// platform probing for deterministic tests.
pub fn power_source() -> PowerSource {
    if let Ok(v) = std::env::var("MESIMON_POWER_SOURCE") {
        if let Some(p) = parse_power_source_override(&v) {
            return p;
        }
    }
    #[cfg(target_os = "macos")]
    {
        mac::power_source()
    }
    #[cfg(target_os = "linux")]
    {
        if is_wsl() {
            return PowerSource::Unknown;
        }
        power_source_from_linux_dir(Path::new("/sys/class/power_supply"))
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        PowerSource::Unknown
    }
}

fn parse_power_source_override(raw: &str) -> Option<PowerSource> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "ac" => Some(PowerSource::Ac),
        "desktop" => Some(PowerSource::Desktop),
        "battery" => Some(PowerSource::Battery),
        "unknown" => Some(PowerSource::Unknown),
        _ => None,
    }
}

/// Classify Linux power state from a `/sys/class/power_supply`-shaped directory.
/// Pure filesystem read so unit tests exercise every laptop/desktop/USB-C/UPS
/// and peripheral-battery case on any OS.
pub fn power_source_from_linux_dir(dir: &Path) -> PowerSource {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return PowerSource::Unknown;
    };
    let mut has_system_battery = false;
    let mut any_external_online = false;
    let mut any_battery_discharging = false;
    let mut any_ups_discharging = false;
    let mut any_battery_ac_status = false;
    let mut unreadable_supply = false;

    for entry in entries.flatten() {
        let path = entry.path();
        // Ignore peripheral / device supplies (e.g. wireless mouse or keyboard
        // batteries) so they never make a mains desktop read as on battery.
        if let Ok(scope) = std::fs::read_to_string(path.join("scope")) {
            if scope.trim().eq_ignore_ascii_case("Device") {
                continue;
            }
        }
        let Ok(kind) = std::fs::read_to_string(path.join("type")) else {
            unreadable_supply = true;
            continue;
        };
        let kind = kind.trim();
        if kind.eq_ignore_ascii_case("Battery") || kind.eq_ignore_ascii_case("UPS") {
            let is_ups = kind.eq_ignore_ascii_case("UPS");
            has_system_battery = true;
            if let Ok(status) = std::fs::read_to_string(path.join("status")) {
                let status = status.trim();
                if status.eq_ignore_ascii_case("Discharging") {
                    any_battery_discharging = true;
                    if is_ups {
                        any_ups_discharging = true;
                    }
                } else if status.eq_ignore_ascii_case("Charging")
                    || status.eq_ignore_ascii_case("Full")
                    || status.eq_ignore_ascii_case("Not charging")
                    || (is_ups && status.eq_ignore_ascii_case("Online"))
                {
                    any_battery_ac_status = true;
                }
            }
        } else if matches!(
            kind,
            "Mains" | "USB" | "USB_PD" | "USB_C" | "USB_DCP" | "USB_CDP" | "USB_ACA"
        ) && std::fs::read_to_string(path.join("online")).is_ok_and(|v| v.trim() == "1")
        {
            any_external_online = true;
        }
    }

    if any_ups_discharging {
        PowerSource::Battery
    } else if any_external_online {
        PowerSource::Ac
    } else if !has_system_battery {
        if unreadable_supply {
            PowerSource::Unknown
        } else {
            PowerSource::Desktop
        }
    } else if any_battery_discharging {
        PowerSource::Battery
    } else if unreadable_supply {
        PowerSource::Unknown
    } else if any_battery_ac_status {
        PowerSource::Ac
    } else {
        PowerSource::Unknown
    }
}

/// What the ladder answered: how this machine can be held awake, if it can.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hold {
    /// A power assertion taken by this process (macOS).
    Native,
    /// A program we spawn and kill.
    Spawn(Rung),
    /// Nothing here can hold it.
    None,
}

/// A spawned holder: which one, and the program that runs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rung {
    kind: Kind,
    prog: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RungKind {
    /// Logind idle and sleep locks, wrapped around a reader of our pipe.
    Systemd,
    /// Apple's wrapper watches `cat`, which exits when our pipe closes.
    Caffeinate,
    /// `powershell.exe` through WSL interop, holding the Windows host.
    Windows,
    /// Whatever `MESIMON_CAFFEINATE` named. We hold its stdin and kill it;
    /// what it does in between is its own.
    Custom,
}

type Kind = RungKind;

impl Rung {
    pub fn kind(&self) -> RungKind {
        self.kind
    }

    pub fn prog(&self) -> &str {
        &self.prog
    }

    /// The command line for `why`. Built here rather than at `find` time so the
    /// ladder stays a pure answer about the machine and this stays testable
    /// with no process in it.
    pub fn argv_for(&self, why: &str) -> Vec<String> {
        let mut v = vec![self.prog.clone()];
        match self.kind {
            Kind::Systemd => {
                v.push("--what=idle:sleep".into());
                v.push("--who=mesimon".into());
                v.push(format!("--why={why}"));
                v.push("--mode=block".into());
                // `cat` on the stdin pipe we hold, and this is the whole
                // crash story: the kernel closing our end is what ends the
                // hold, so a SIGKILL, a panic and the reload's `exec` are
                // all covered without a `Drop` of ours running.
                v.push("cat".into());
            }
            Kind::Windows => {
                v.push("-NoProfile".into());
                v.push("-NonInteractive".into());
                v.push("-Command".into());
                v.push(windows_script());
            }
            Kind::Caffeinate => {
                v.push("-i".into());
                v.push("cat".into());
            }
            Kind::Custom => {}
        }
        v
    }

    pub fn argv(&self) -> Vec<String> {
        self.argv_for(AGENT_WHY)
    }

    /// Is this the one rung whose process is on the far side of the WSL
    /// boundary, where a kill may not cross — so the pid it prints is worth
    /// reading?
    fn windows(&self) -> bool {
        self.kind == Kind::Windows
    }
}

impl Hold {
    /// A rung that is just a program, the way `MESIMON_CAFFEINATE=<program>`
    /// names one. Available for tests in this crate and downstream crates.
    pub fn program(prog: &str) -> Hold {
        Hold::Spawn(Rung { kind: Kind::Custom, prog: prog.to_string() })
    }
}

/// The script the WSL bridge runs. A CONSTANT: no ticket text, no id, no
/// word of the user's reaches it.
fn windows_script() -> String {
    format!(
        "$ErrorActionPreference='Stop'; \
         Add-Type -Namespace Mesimon -Name Power -MemberDefinition \
         '[DllImport(\"kernel32.dll\")] public static extern uint SetThreadExecutionState(uint f);'; \
         [Console]::Out.WriteLine($PID); [Console]::Out.Flush(); \
         [Mesimon.Power]::SetThreadExecutionState(0x80000001) | Out-Null; \
         $b = New-Object byte[] 1; \
         [Console]::OpenStandardInput().ReadAsync($b,0,1).Wait({WSL_MAX_HOLD_MS}) | Out-Null; \
         [Mesimon.Power]::SetThreadExecutionState(0x80000000) | Out-Null"
    )
}

/// The ladder, read off the environment and the machine.
pub fn find() -> Hold {
    find_from(
        std::env::var("MESIMON_CAFFEINATE").ok().as_deref(),
        cfg!(target_os = "macos"),
        is_wsl(),
        which_on_path,
    )
}

/// Every input is a parameter, so every rung is exercised on every platform
/// instead of half the ladder going untested on each.
pub fn find_from(
    env: Option<&str>,
    macos: bool,
    wsl: bool,
    which: impl Fn(&str) -> Option<PathBuf>,
) -> Hold {
    match env.map(str::trim).filter(|v| !v.is_empty()) {
        Some(v) if v.eq_ignore_ascii_case("off") => return Hold::None,
        Some(v) if v.eq_ignore_ascii_case("windows") => {
            let prog = which("powershell.exe")
                .map(|_| "powershell.exe".to_string())
                .unwrap_or_else(|| WSL_POWERSHELL.to_string());
            return Hold::Spawn(Rung { kind: Kind::Windows, prog });
        }
        Some(v) => {
            let kind = if Path::new(v).file_name().is_some_and(|n| n == "caffeinate") {
                Kind::Caffeinate
            } else {
                Kind::Custom
            };
            return Hold::Spawn(Rung { kind, prog: v.to_string() });
        }
        None => {}
    }
    if macos {
        return Hold::Native;
    }
    // Under WSL a Linux inhibitor governs the WSL VM and not the host that
    // decides when to sleep, so answering here would be a rung that looks
    // like it works. `MESIMON_CAFFEINATE=windows` is the way in until
    // somebody has watched that bridge work.
    if wsl {
        return Hold::None;
    }
    match which("systemd-inhibit") {
        Some(_) => Hold::Spawn(Rung { kind: Kind::Systemd, prog: "systemd-inhibit".into() }),
        None => Hold::None,
    }
}

/// The hold itself: at most one, taken on the edge into work and dropped on
/// the edge out of it.
pub struct Caffeine {
    hold: Hold,
    why: String,
    held: Option<Held>,
    /// An acquire that failed is not retried until the want goes away and
    /// comes back — otherwise a machine that refuses would be asked ten
    /// times a second for as long as the hold was wanted.
    failed: bool,
    trouble: Option<String>,
}

enum Held {
    /// A power assertion of ours, by id.
    Assertion(u32),
    /// A holder process. `win_pid` is what the Windows bridge printed, read
    /// on a thread so nothing here ever blocks on a pipe.
    Child { child: Child, win_pid: Option<Arc<Mutex<Option<u32>>>> },
}

impl Caffeine {
    pub fn new(hold: Hold) -> Self {
        Self::new_with_why(hold, AGENT_WHY)
    }

    pub fn new_with_why(hold: Hold, why: impl Into<String>) -> Self {
        Caffeine { hold, why: why.into(), held: None, failed: false, trouble: None }
    }

    /// Is there any way to hold this machine awake? The Settings row asks,
    /// so that a preference which can do nothing here says so.
    pub fn possible(&self) -> bool {
        !matches!(self.hold, Hold::None)
    }

    /// Is one held RIGHT NOW? This is what the header's mark draws, so it
    /// must be the fact and never the intention.
    pub fn holding(&self) -> bool {
        self.held.is_some()
    }

    /// Driven once an observer beat with the activity level. Two jobs: notice a
    /// holder that DIED on its own, then act on the edge.
    pub fn drive(&mut self, want: bool) {
        let died = match self.held.as_mut() {
            Some(Held::Child { child, .. }) => matches!(child.try_wait(), Ok(Some(_))),
            _ => false,
        };
        if died {
            let word = self.word().to_string();
            self.held = None;
            self.failed = true;
            self.trouble =
                Some(format!("keep awake: {word} stopped ∙ the machine is not being held"));
        }
        if !want {
            self.failed = false;
            if let Some(h) = self.held.take() {
                release(h);
            }
            return;
        }
        if self.held.is_some() || self.failed || !self.possible() {
            return;
        }
        match self.acquire() {
            Ok(h) => self.held = Some(h),
            Err(why) => {
                self.failed = true;
                self.trouble = Some(why);
            }
        }
    }

    /// What went wrong, once — the board's own loop puts it in the status
    /// line, the way it does for the notification thread.
    pub fn trouble(&mut self) -> Option<String> {
        self.trouble.take()
    }

    pub fn report_trouble(&mut self, trouble: String) {
        self.trouble = Some(trouble);
    }

    fn word(&self) -> &str {
        match &self.hold {
            Hold::Native => "the power assertion",
            Hold::Spawn(r) => &r.prog,
            Hold::None => "nothing",
        }
    }

    fn acquire(&self) -> Result<Held, String> {
        match &self.hold {
            Hold::Native => acquire_native(&self.why).map(Held::Assertion),
            Hold::Spawn(rung) => spawn(rung, &self.why),
            Hold::None => Err("nothing on this machine can hold it awake".into()),
        }
    }
}

impl Drop for Caffeine {
    fn drop(&mut self) {
        self.drive(false);
    }
}

/// Spawn a holder. Its stdin is a pipe WE hold: closing it is the release
/// built-in backends rely on, including after SIGKILL or exec.
fn spawn(rung: &Rung, why: &str) -> Result<Held, String> {
    let argv = rung.argv_for(why);
    let Some((prog, rest)) = argv.split_first() else {
        return Err("keep awake: nothing to run".into());
    };
    let mut cmd = Command::new(prog);
    cmd.args(rest)
        .stdin(Stdio::piped())
        .stdout(if rung.windows() { Stdio::piped() } else { Stdio::null() })
        .stderr(Stdio::null());
    let mut child = cmd.spawn().map_err(|e| format!("keep awake: {prog} did not start ∙ {e}"))?;
    let win_pid = rung.windows().then(|| read_pid(&mut child));
    Ok(Held::Child { child, win_pid })
}

/// Read the Windows holder's own pid off its first line, on a thread — the
/// loop may never block on a pipe, and the pid is not wanted until release.
fn read_pid(child: &mut Child) -> Arc<Mutex<Option<u32>>> {
    let slot: Arc<Mutex<Option<u32>>> = Arc::new(Mutex::new(None));
    let Some(out) = child.stdout.take() else { return slot };
    let into = Arc::clone(&slot);
    let _ = std::thread::Builder::new().name("mesimon-awake-pid".into()).spawn(move || {
        use std::io::BufRead;
        let mut line = String::new();
        if std::io::BufReader::new(out).read_line(&mut line).is_ok() {
            if let Ok(pid) = line.trim().parse::<u32>() {
                *into.lock().unwrap_or_else(|e| e.into_inner()) = Some(pid);
            }
        }
    });
    slot
}

fn release(held: Held) {
    match held {
        Held::Assertion(id) => release_native(id),
        Held::Child { mut child, win_pid } => {
            drop(child.stdin.take());
            let _ = child.kill();
            let _ = child.wait();
            if let Some(slot) = win_pid {
                let pid = *slot.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(pid) = pid {
                    if let Ok(killer) = Command::new("taskkill.exe")
                        .args(["/F", "/PID", &pid.to_string()])
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .spawn()
                    {
                        let killer = Arc::new(Mutex::new(Some(killer)));
                        let for_thread = Arc::clone(&killer);
                        if std::thread::Builder::new()
                            .name("mesimon-awake-reap".into())
                            .spawn(move || {
                                let child =
                                    for_thread.lock().unwrap_or_else(|e| e.into_inner()).take();
                                if let Some(mut c) = child {
                                    let _ = c.wait();
                                }
                            })
                            .is_err()
                        {
                            let child = killer.lock().unwrap_or_else(|e| e.into_inner()).take();
                            if let Some(mut c) = child {
                                let _ = c.wait();
                            }
                        }
                    }
                }
            }
        }
    }
}

fn acquire_native(why: &str) -> Result<u32, String> {
    #[cfg(target_os = "macos")]
    {
        mac::acquire(mac::PREVENT_IDLE_SLEEP, why)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = why;
        Err("no power assertion API on this platform".into())
    }
}

fn release_native(id: u32) {
    #[cfg(target_os = "macos")]
    {
        mac::release(id);
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = id;
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use super::PowerSource;
    use std::ffi::CStr;
    use std::os::raw::{c_char, c_void};

    type CFTypeRef = *const c_void;
    type CFStringRef = *const c_void;
    type CFArrayRef = *const c_void;

    /// `kIOPMAssertionTypePreventUserIdleSystemSleep`. The SYSTEM's idle
    /// sleep and not the display's: the machine keeps working, the screen
    /// still sleeps and still locks.
    pub const PREVENT_IDLE_SLEEP: &str = "PreventUserIdleSystemSleep";
    /// `kIOPMAssertionLevelOn`.
    const LEVEL_ON: u32 = 255;
    /// `kCFStringEncodingUTF8`.
    const UTF8: u32 = 0x0800_0100;
    /// `kIOReturnSuccess`.
    const SUCCESS: i32 = 0;

    #[allow(non_snake_case)]
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFStringCreateWithCString(
            alloc: *const c_void,
            cstr: *const c_char,
            encoding: u32,
        ) -> CFStringRef;
        fn CFStringGetCString(
            the_string: CFStringRef,
            buffer: *mut c_char,
            buffer_size: isize,
            encoding: u32,
        ) -> u8;
        fn CFArrayGetCount(the_array: CFArrayRef) -> isize;
        fn CFRelease(cf: *const c_void);
    }

    #[allow(non_snake_case)]
    #[link(name = "IOKit", kind = "framework")]
    extern "C" {
        fn IOPMAssertionCreateWithName(
            assertion_type: CFStringRef,
            level: u32,
            name: CFStringRef,
            id: *mut u32,
        ) -> i32;
        fn IOPMAssertionRelease(id: u32) -> i32;
        fn IOPSCopyPowerSourcesInfo() -> CFTypeRef;
        fn IOPSCopyPowerSourcesList(blob: CFTypeRef) -> CFArrayRef;
        fn IOPSGetProvidingPowerSourceType(snapshot: CFTypeRef) -> CFStringRef;
    }

    pub fn acquire(kind: &str, name: &str) -> Result<u32, String> {
        let kind = std::ffi::CString::new(kind).map_err(|_| "assertion type has a NUL")?;
        let name = std::ffi::CString::new(name).map_err(|_| "assertion name has a NUL")?;
        // SAFETY: both strings are NUL-terminated and live across the calls;
        // every pointer handed back is checked before use, and each CFString
        // is released exactly once on every road out.
        unsafe {
            let t = CFStringCreateWithCString(std::ptr::null(), kind.as_ptr(), UTF8);
            if t.is_null() {
                return Err("could not make the assertion type string".into());
            }
            let n = CFStringCreateWithCString(std::ptr::null(), name.as_ptr(), UTF8);
            if n.is_null() {
                CFRelease(t);
                return Err("could not make the assertion name string".into());
            }
            let mut id: u32 = 0;
            let rc = IOPMAssertionCreateWithName(t, LEVEL_ON, n, &mut id);
            CFRelease(n);
            CFRelease(t);
            if rc == SUCCESS {
                Ok(id)
            } else {
                Err(format!("the system refused the wake assertion ({rc})"))
            }
        }
    }

    pub fn release(id: u32) {
        // SAFETY: `id` is one this process took and has not released.
        unsafe {
            IOPMAssertionRelease(id);
        }
    }

    pub fn power_source() -> PowerSource {
        // SAFETY: `IOPSCopyPowerSourcesInfo` and `IOPSCopyPowerSourcesList`
        // follow the CoreFoundation Create/Copy rule and are released once
        // each; `IOPSGetProvidingPowerSourceType` follows the Get rule and
        // returns a borrowed reference valid while `blob` lives.
        unsafe {
            let blob = IOPSCopyPowerSourcesInfo();
            if blob.is_null() {
                return PowerSource::Unknown;
            }
            let list = IOPSCopyPowerSourcesList(blob);
            let count = if list.is_null() { -1 } else { CFArrayGetCount(list) };
            if !list.is_null() {
                CFRelease(list);
            }
            let kind = IOPSGetProvidingPowerSourceType(blob);
            let mut buf = [0 as c_char; 64];
            let ok = !kind.is_null()
                && CFStringGetCString(kind, buf.as_mut_ptr(), buf.len() as isize, UTF8) != 0;
            CFRelease(blob);
            if !ok {
                return if count == 0 { PowerSource::Desktop } else { PowerSource::Unknown };
            }
            let s = CStr::from_ptr(buf.as_ptr()).to_string_lossy();
            match s.as_ref() {
                "AC Power" => {
                    if count == 0 {
                        PowerSource::Desktop
                    } else {
                        PowerSource::Ac
                    }
                }
                "Battery Power" | "UPS Power" => PowerSource::Battery,
                _ => PowerSource::Unknown,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none(_: &str) -> Option<PathBuf> {
        None
    }
    fn all(n: &str) -> Option<PathBuf> {
        Some(PathBuf::from(format!("/usr/bin/{n}")))
    }

    #[test]
    fn the_env_wins_every_rung() {
        assert_eq!(find_from(Some("off"), true, false, all), Hold::None, "even on macOS");
        assert_eq!(find_from(Some(" OFF "), false, true, all), Hold::None, "trimmed, case-blind");
        let Hold::Spawn(r) = find_from(Some("caffeinate"), true, false, none) else {
            panic!("a program outranks the native rung — it was asked for by name");
        };
        assert_eq!(
            r.argv(),
            vec!["caffeinate", "-i", "cat"],
            "the wrapper watches our pipe reader"
        );
        let Hold::Spawn(r) = find_from(Some("/usr/bin/caffeinate"), true, false, none) else {
            panic!("absolute caffeinate path");
        };
        assert_eq!(r.argv(), vec!["/usr/bin/caffeinate", "-i", "cat"]);
        assert_eq!(find_from(Some("   "), false, false, none), find_from(None, false, false, none));
    }

    #[test]
    fn the_platform_answers_when_the_env_does_not() {
        assert_eq!(find_from(None, true, false, none), Hold::Native, "no child, no PATH");
        assert_eq!(find_from(None, false, false, none), Hold::None, "no systemd-inhibit, no rung");
        let Hold::Spawn(r) = find_from(None, false, false, all) else {
            panic!("systemd-inhibit answers")
        };
        let argv = r.argv_for("mesimon: Remote Control (demo)");
        assert_eq!(argv[0], "systemd-inhibit");
        assert!(argv.contains(&"--what=idle:sleep".to_string()));
        assert!(argv.contains(&"--why=mesimon: Remote Control (demo)".to_string()));
        assert!(argv.contains(&"--mode=block".to_string()));
        assert_eq!(argv.last().map(String::as_str), Some("cat"));
    }

    #[test]
    fn wsl_answers_nothing_until_it_is_asked_for() {
        assert_eq!(find_from(None, false, true, all), Hold::None);
        let Hold::Spawn(r) = find_from(Some("windows"), false, true, all) else {
            panic!("the bridge is opt-in, and this opted in");
        };
        assert!(r.windows());
        let argv = r.argv();
        assert_eq!(argv[0], "powershell.exe");
        assert!(argv.contains(&"-NoProfile".to_string()));
        let Hold::Spawn(r) = find_from(Some("windows"), false, true, none) else {
            panic!("still a rung")
        };
        assert_eq!(r.argv()[0], WSL_POWERSHELL);
    }

    #[test]
    fn the_windows_script_is_a_constant_with_its_own_cap_in_it() {
        let s = windows_script();
        assert!(s.contains("SetThreadExecutionState(0x80000001)"));
        assert!(s.contains("SetThreadExecutionState(0x80000000)"));
        assert!(s.contains(&WSL_MAX_HOLD_MS.to_string()));
        assert!(s.contains("$PID"));
        assert_eq!(s.matches("ReadAsync").count(), 1);
        assert_eq!(WSL_MAX_HOLD_MS, 14_400_000);
    }

    #[test]
    fn remote_why_scrubs_and_caps() {
        assert_eq!(remote_why("mesimon"), "mesimon: Remote Control (mesimon)");
        assert_eq!(remote_why("   "), "mesimon: Remote Control");
        let long = "a".repeat(200);
        let why = remote_why(&long);
        assert!(
            why.len() < 128,
            "must fit macOS IOKit's 128-char assertion name cap: {}",
            why.len()
        );
    }

    #[test]
    fn linux_power_supply_classifies_desktop_ac_usbc_battery_and_missing() {
        let missing = PathBuf::from("/nonexistent/mesimon-power-supply-test");
        assert_eq!(power_source_from_linux_dir(&missing), PowerSource::Unknown);

        // Empty power_supply dir (desktop/VM with no battery) -> Desktop (allows AC hold).
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(power_source_from_linux_dir(dir.path()), PowerSource::Desktop);
        assert!(PowerSource::Desktop.allows_ac_hold());

        // Laptop on battery: BAT0 Discharging, AC offline.
        std::fs::create_dir(dir.path().join("BAT0")).unwrap();
        std::fs::write(dir.path().join("BAT0/type"), "Battery\n").unwrap();
        std::fs::write(dir.path().join("BAT0/status"), "Discharging\n").unwrap();
        std::fs::create_dir(dir.path().join("AC")).unwrap();
        std::fs::write(dir.path().join("AC/type"), "Mains\n").unwrap();
        std::fs::write(dir.path().join("AC/online"), "0\n").unwrap();
        assert_eq!(power_source_from_linux_dir(dir.path()), PowerSource::Battery);
        assert!(!PowerSource::Battery.allows_ac_hold());

        // Plugged into Mains -> Ac.
        std::fs::write(dir.path().join("AC/online"), "1\n").unwrap();
        assert_eq!(power_source_from_linux_dir(dir.path()), PowerSource::Ac);
        assert!(PowerSource::Ac.allows_ac_hold());

        // USB-C PD charger without Mains online, battery reports Charging -> Ac.
        std::fs::write(dir.path().join("AC/online"), "0\n").unwrap();
        std::fs::write(dir.path().join("BAT0/status"), "Charging\n").unwrap();
        assert_eq!(power_source_from_linux_dir(dir.path()), PowerSource::Ac);

        // USB_PD supply online -> Ac even if battery status unreadable.
        std::fs::remove_file(dir.path().join("BAT0/status")).unwrap();
        std::fs::create_dir(dir.path().join("ucsi-source")).unwrap();
        std::fs::write(dir.path().join("ucsi-source/type"), "USB_PD\n").unwrap();
        std::fs::write(dir.path().join("ucsi-source/online"), "1\n").unwrap();
        assert_eq!(power_source_from_linux_dir(dir.path()), PowerSource::Ac);
    }

    #[test]
    fn linux_power_supply_ignores_peripheral_device_batteries_and_handles_ups_and_errors() {
        // Desktop with a discharging wireless mouse (`scope=Device`) is still Desktop.
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("hidpp_battery_0")).unwrap();
        std::fs::write(dir.path().join("hidpp_battery_0/scope"), "Device\n").unwrap();
        std::fs::write(dir.path().join("hidpp_battery_0/type"), "Battery\n").unwrap();
        std::fs::write(dir.path().join("hidpp_battery_0/status"), "Discharging\n").unwrap();
        assert_eq!(power_source_from_linux_dir(dir.path()), PowerSource::Desktop);

        // Discharging UPS is classified as Battery, not Desktop.
        std::fs::create_dir(dir.path().join("hid-ups")).unwrap();
        std::fs::write(dir.path().join("hid-ups/type"), "UPS\n").unwrap();
        std::fs::write(dir.path().join("hid-ups/status"), "Discharging\n").unwrap();
        assert_eq!(power_source_from_linux_dir(dir.path()), PowerSource::Battery);

        // UPS back on AC (`Online` or `Charging`) returns Ac.
        std::fs::write(dir.path().join("hid-ups/status"), "Online\n").unwrap();
        assert_eq!(power_source_from_linux_dir(dir.path()), PowerSource::Ac);

        // Unreadable supply `type` with no confirmed mains online fails closed to Unknown.
        let unreadable = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(unreadable.path().join("mystery/type")).unwrap();
        assert_eq!(power_source_from_linux_dir(unreadable.path()), PowerSource::Unknown);

        // BAT0=Full + unreadable second supply + no online mains also fails closed to Unknown.
        std::fs::create_dir(unreadable.path().join("BAT0")).unwrap();
        std::fs::write(unreadable.path().join("BAT0/type"), "Battery\n").unwrap();
        std::fs::write(unreadable.path().join("BAT0/status"), "Full\n").unwrap();
        assert_eq!(power_source_from_linux_dir(unreadable.path()), PowerSource::Unknown);

        // Same unreadable supply WITH a confirmed online Mains still returns Ac.
        std::fs::create_dir(unreadable.path().join("AC")).unwrap();
        std::fs::write(unreadable.path().join("AC/type"), "Mains\n").unwrap();
        std::fs::write(unreadable.path().join("AC/online"), "1\n").unwrap();
        assert_eq!(power_source_from_linux_dir(unreadable.path()), PowerSource::Ac);
    }

    #[test]
    fn a_board_with_no_rung_holds_nothing_and_says_nothing() {
        let mut c = Caffeine::new(Hold::None);
        assert!(!c.possible());
        c.drive(true);
        assert!(!c.holding());
        assert_eq!(c.trouble(), None);
    }

    #[test]
    fn a_refused_hold_is_said_once_and_not_retried() {
        let mut c = Caffeine::new(Hold::Spawn(Rung {
            kind: Kind::Custom,
            prog: "/nonexistent/mesimon-keep-awake".into(),
        }));
        c.drive(true);
        assert!(!c.holding());
        let said = c.trouble().expect("a rung that will not start is worth a sentence");
        assert!(said.contains("did not start"), "{said}");
        c.drive(true);
        assert_eq!(c.trouble(), None);
        c.drive(false);
        c.drive(true);
        assert!(c.trouble().is_some());
    }

    #[test]
    fn holding_is_an_edge_and_the_release_kills_the_child() {
        let mut c = Caffeine::new(Hold::Spawn(Rung { kind: Kind::Custom, prog: "cat".into() }));
        c.drive(true);
        assert!(c.holding(), "{:?}", c.trouble);
        let pid = match &c.held {
            Some(Held::Child { child, .. }) => child.id(),
            _ => panic!("a spawned rung holds a child"),
        };
        c.drive(true);
        match &c.held {
            Some(Held::Child { child, .. }) => assert_eq!(child.id(), pid, "no second child"),
            _ => panic!("still holding"),
        }
        c.drive(false);
        assert!(!c.holding());
        assert_eq!(unsafe { libc::kill(pid as i32, 0) }, -1, "the holder is gone");
        c.drive(false);
    }

    #[test]
    fn a_holder_that_dies_on_its_own_lets_go_of_the_mark() {
        let mut c = Caffeine::new(Hold::Spawn(Rung { kind: Kind::Custom, prog: "true".into() }));
        c.drive(true);
        let mut said = None;
        for _ in 0..200 {
            c.drive(true);
            if !c.holding() {
                said = c.trouble();
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(!c.holding());
        let said = said.expect("and it is worth one sentence");
        assert!(said.contains("stopped"), "{said}");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn caffeinate_override_ends_on_pipe_eof_without_a_parent_kill() {
        let mut c = Caffeine::new(find_from(Some("/usr/bin/caffeinate"), true, false, none));
        c.drive(true);
        assert!(c.holding(), "{:?}", c.trouble);
        let Some(Held::Child { child, .. }) = c.held.as_mut() else {
            panic!("the override is a subprocess");
        };
        drop(child.stdin.take());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while child.try_wait().unwrap().is_none() {
            assert!(std::time::Instant::now() < deadline, "holder survived EOF");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        c.drive(true);
        assert!(!c.holding());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_native_assertion_is_taken_and_released() {
        let mut c = Caffeine::new_with_why(Hold::Native, remote_why("test-board"));
        c.drive(true);
        assert!(c.holding(), "IOKit refused: {:?}", c.trouble);
        c.drive(false);
        assert!(!c.holding());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_power_source_reads_real_iokit() {
        let p = mac::power_source();
        assert_ne!(p, PowerSource::Unknown, "macOS IOKit should report AC, Desktop, or Battery");
    }
}
