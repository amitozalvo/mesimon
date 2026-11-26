//! Power assertion and subprocess backends for the board's keep-awake observer.
//!
//! The platform keep-awake primitive and AC-power probe live in
//! `mesimon_daemon::caffeine`, shared between the TUI's working-agent observer
//! (`caffeine_watch`) and the daemon's Remote Control hold (`remote_awake`).

pub use mesimon_daemon::caffeine::{find, is_wsl, power_source, Caffeine, Hold, RungKind};

/// What `mesimon doctor` says: whether each keep-awake preference is on, the
/// current host power source, which rung would answer — named even while off,
/// because "would it work if I turned it on" is the question somebody reads
/// this line to ask — and when nothing here can hold it at all.
pub fn doctor_line() -> String {
    let loaded = crate::prefs::load_home().prefs;
    let agents_word = if loaded.keep_awake { "on" } else { "off" };
    let remote_word = if loaded.keep_awake_remote {
        "on (AC power, 15 min after remote use)"
    } else {
        "off"
    };
    let prefs_summary = if !loaded.keep_awake && !loaded.keep_awake_remote {
        "off (Settings turns it on)".to_string()
    } else {
        format!("agents: {agents_word} ∙ remote control: {remote_word}")
    };
    let power = power_source().label();
    let env = std::env::var("MESIMON_CAFFEINATE").ok().filter(|v| !v.trim().is_empty());
    let rung = match (env.as_deref().map(str::trim), find()) {
        (Some(v), _) if v.eq_ignore_ascii_case("off") => {
            "nothing holds it ∙ MESIMON_CAFFEINATE=off (disables both)".to_string()
        }
        (_, Hold::Native) => format!(
            "power: {power} ∙ an IOKit PreventUserIdleSystemSleep assertion ∙ the display still \
             sleeps, and a closed lid without an external display still sleeps ∙ pmset -g assertions names it"
        ),
        (Some(v), Hold::Spawn(r)) if v.eq_ignore_ascii_case("windows") => format!(
            "power: {power} ∙ {} bridges to the Windows host (unverified, 4h cap, no AC check — \
             MESIMON_CAFFEINATE=windows asked for it)",
            r.prog()
        ),
        (Some(_), Hold::Spawn(r)) if r.kind() == RungKind::Caffeinate => {
            format!("power: {power} ∙ {} -i cat ($MESIMON_CAFFEINATE) ∙ releases on stdin EOF", r.prog())
        }
        (Some(_), Hold::Spawn(r)) => format!(
            "power: {power} ∙ {} ($MESIMON_CAFFEINATE) ∙ custom holder MUST release on stdin EOF, \
             including children",
            r.prog()
        ),
        (_, Hold::Spawn(r)) => format!(
            "power: {power} ∙ {} --what=idle:sleep ∙ may also block explicit suspend depending on \
             desktop policy ∙ systemd-inhibit --list names it",
            r.prog()
        ),
        (_, Hold::None) if is_wsl() => {
            "nothing here can hold it ∙ the Windows host owns sleep under WSL ∙ Remote Control \
             keep-awake is unsupported on WSL ∙ MESIMON_CAFFEINATE=windows bridges agent turns (unverified)"
                .to_string()
        }
        (_, Hold::None) => "nothing here can hold it ∙ no systemd-inhibit on PATH ∙ \
                            MESIMON_CAFFEINATE names a program that can"
            .to_string(),
    };
    format!("{prefs_summary} ∙ {rung}")
}
