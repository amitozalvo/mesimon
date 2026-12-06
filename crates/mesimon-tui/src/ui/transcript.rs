//! A conversation's words as the ticket page draws them: when a message
//! was written and the steps that followed it. The board's transcript
//! dialog (T-921) that once drew here is gone (T-1777); the ticket page
//! reads the whole conversation.

/// When a message was written: the clock today, how long ago before that.
pub(crate) fn when(ms: Option<u64>, now_ms: u64) -> String {
    match ms {
        Some(ms) if crate::frame_clock::before(now_ms, ms.saturating_add(20 * 3_600_000)) => {
            crate::localtime::clock_word(ms / 1000).unwrap_or_default()
        }
        Some(ms) => crate::text::age_slot(now_ms, ms, false),
        None => String::new(),
    }
}

/// `9 steps ∙ Read, Edit, Bash`: what followed the message.
pub(super) fn steps_word(steps: usize, tools: &[String]) -> String {
    match steps {
        0 => String::new(),
        1 => format!("1 step ∙ {}", tools.join(", ")),
        n => format!("{n} steps ∙ {}", tools.join(", ")),
    }
}
