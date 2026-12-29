//! One request to a daemon over its `orch.sock`: connect, one line out, one
//! line back. The TUI's board scan, `doctor`, the `mesimon mcp` shim and a
//! linked board's daemon (T-733) each spelled this for themselves; the
//! words each says about a failure stay its own, so `Fault` says where.

use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use mesimon_core::command::{
    Command, CrownNoteView, Envelope, Response, WireRequest, MCP_PROTOCOL,
};
use mesimon_core::mcp::CROWN_RULES_AT;
use mesimon_core::Principal;

/// Where a one-shot call failed.
#[derive(Debug)]
pub enum Fault {
    /// No connection: nobody listening, or the socket could not be set up.
    Connect(io::Error),
    /// The request did not go (zero bytes written).
    Send(io::Error),
    /// Part of the request went before the write failed.
    PartialSend(io::Error),
    /// No answer in time.
    Receive(io::Error),
    /// The daemon closed the connection with no line.
    Closed,
    /// A line this build cannot read.
    Unreadable(serde_json::Error),
}

/// Send `env` to the daemon at `sock` and read its one line back. A `None`
/// timeout waits as the socket does by default.
pub fn one_shot(
    sock: &Path,
    env: &Envelope,
    write: Option<Duration>,
    read: Option<Duration>,
) -> Result<Response, Fault> {
    exchange(sock, env, write, read)
}

/// A daemon from v0.1.0-beta.24 to beta.32 refusing a reader newer than
/// itself, before it dispatches anything. Those are out in the world: this is
/// their wording, matched whole and never edited (T-1889). No later daemon
/// says it.
const NEWER_READER_REFUSED: &str = "The running Mesimon daemon is older than this session's \
    Mesimon binary. This request was not applied. Pressing U on the board hands over the daemon to \
    the newer binary. raise_hand remains available to tell the person that the daemon needs a \
    handover.";

/// MCP states the response contract on every call, including --call's
/// short-lived process. All policy remains at the daemon's dispatch. A daemon
/// that refuses this build's number is asked again a number lower, down to
/// its own: the refusal comes before dispatch, so the request runs once, and
/// the first number admitted has the newest answers that daemon gives.
pub fn one_shot_mcp(
    sock: &Path,
    env: &Envelope,
    read: Option<Duration>,
) -> Result<Response, Fault> {
    step_down(MCP_PROTOCOL, |protocol| one_shot_at(sock, env, read, protocol))
}

fn one_shot_at(
    sock: &Path,
    env: &Envelope,
    read: Option<Duration>,
    mcp_protocol: u32,
) -> Result<Response, Fault> {
    exchange(
        sock,
        &WireRequest { setup_v1: false, focus_v1: false, envelope: env, mcp_protocol },
        None,
        read,
    )
}

/// The build the daemon at `sock` runs, as `list_board` tells the agent
/// asking. Read as protocol 0, which takes a crown's rules off the answer
/// without counting them as told.
pub fn daemon_build(sock: &Path, principal: Principal, read: Duration) -> Option<String> {
    let env = Envelope { principal, command: Command::AgentListBoard };
    match one_shot_at(sock, &env, Some(read), 0).ok()? {
        Response::AgentBoard { board } => Some(board.daemon?.build),
        _ => None,
    }
}

fn step_down(
    own: u32,
    mut send: impl FnMut(u32) -> Result<Response, Fault>,
) -> Result<Response, Fault> {
    let mut protocol = own;
    let mut owed = None;
    loop {
        let answer = send(protocol)?;
        if protocol <= 1 || !newer_reader_refused(&answer) {
            return Ok(with_owed_rules(owed, answer));
        }
        // beta.24 wraps even this refusal in the crown's rules and counts
        // them told, so they are kept for the answer.
        if let Response::CrownRules { rules, notes, .. } = answer {
            owed.get_or_insert((rules, notes));
        }
        protocol -= 1;
    }
}

fn newer_reader_refused(answer: &Response) -> bool {
    match answer {
        Response::CrownRules { inner, .. } => newer_reader_refused(inner),
        Response::Err { message } => message == NEWER_READER_REFUSED,
        _ => false,
    }
}

/// `answer` with the rules a refusal carried, unless it brings the rules
/// itself: a pointer to them is not them.
fn with_owed_rules(owed: Option<(String, Vec<CrownNoteView>)>, answer: Response) -> Response {
    let Some((rules, notes)) = owed else { return answer };
    match answer {
        Response::CrownRules { rules: ref own, .. } if own != CROWN_RULES_AT => answer,
        Response::CrownRules { inner, .. } => Response::CrownRules { rules, notes, inner },
        inner => Response::CrownRules { rules, notes, inner: Box::new(inner) },
    }
}

fn exchange(
    sock: &Path,
    env: &impl serde::Serialize,
    write: Option<Duration>,
    read: Option<Duration>,
) -> Result<Response, Fault> {
    Line::open(sock, write, read)?.ask(env)
}

/// One connection asked several things in turn: whoever answered the first is
/// who hears the next.
pub(crate) struct Line(BufReader<UnixStream>);

impl Line {
    pub(crate) fn open(
        sock: &Path,
        write: Option<Duration>,
        read: Option<Duration>,
    ) -> Result<Self, Fault> {
        let stream = UnixStream::connect(sock).map_err(Fault::Connect)?;
        mesimon_backend_tmux::set_clofork(&stream).map_err(Fault::Connect)?;
        if write.is_some() {
            stream.set_write_timeout(write).map_err(Fault::Connect)?;
        }
        if read.is_some() {
            stream.set_read_timeout(read).map_err(Fault::Connect)?;
        }
        Ok(Self(BufReader::new(stream)))
    }

    pub(crate) fn ask(&mut self, env: &impl serde::Serialize) -> Result<Response, Fault> {
        let mut payload =
            serde_json::to_string(env).map_err(|e| Fault::Send(io::Error::other(e)))?;
        payload.push('\n');
        write_request(self.0.get_mut(), payload.as_bytes())?;
        let mut line = String::new();
        self.0.read_line(&mut line).map_err(Fault::Receive)?;
        if line.trim().is_empty() {
            return Err(Fault::Closed);
        }
        serde_json::from_str(&line).map_err(Fault::Unreadable)
    }
}

pub(crate) fn write_request(w: &mut impl Write, mut buf: &[u8]) -> Result<(), Fault> {
    let mut wrote_any = false;
    while !buf.is_empty() {
        match w.write(buf) {
            Ok(0) => {
                let err = io::Error::new(io::ErrorKind::WriteZero, "failed to write whole request");
                return Err(if wrote_any { Fault::PartialSend(err) } else { Fault::Send(err) });
            }
            Ok(n) => {
                wrote_any = true;
                buf = &buf[n..];
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => {
                return Err(if wrote_any { Fault::PartialSend(e) } else { Fault::Send(e) });
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refusal() -> Response {
        Response::Err { message: NEWER_READER_REFUSED.into() }
    }

    fn wrapped(rules: &str, inner: Response) -> Response {
        Response::CrownRules { rules: rules.into(), notes: Vec::new(), inner: Box::new(inner) }
    }

    /// A daemon at `daemon`, asked by a build at `own`: the numbers it was
    /// asked with, how often it ran the request, and what came back.
    fn ask(own: u32, daemon: u32, refuse: impl Fn() -> Response) -> (Vec<u32>, u32, Response) {
        let (mut asked, mut ran) = (Vec::new(), 0);
        let answer = step_down(own, |protocol| {
            asked.push(protocol);
            if protocol > daemon {
                return Ok(refuse());
            }
            ran += 1;
            Ok(Response::Ok)
        })
        .unwrap();
        (asked, ran, answer)
    }

    #[test]
    fn a_refused_reader_steps_down_to_the_daemon_s_own_number_and_runs_once() {
        for (daemon, numbers) in [(7, vec![7]), (6, vec![7, 6]), (2, vec![7, 6, 5, 4, 3, 2])] {
            let (asked, ran, answer) = ask(7, daemon, refusal);
            assert_eq!((asked, ran), (numbers, 1));
            assert!(matches!(answer, Response::Ok));
        }
        // Nothing admits it: the refusal is the answer, and the asking ends.
        let (asked, ran, answer) = ask(3, 0, refusal);
        assert_eq!((asked, ran), (vec![3, 2, 1], 0));
        assert!(newer_reader_refused(&answer));
    }

    #[test]
    fn no_other_answer_is_asked_again() {
        for message in ["denied: no", "bad envelope: x", &NEWER_READER_REFUSED[1..]] {
            let (asked, ..) = ask(7, 6, || Response::Err { message: message.into() });
            assert_eq!(asked, [7], "{message}");
        }
        let mut sends = 0;
        let fault = step_down(7, |_| {
            sends += 1;
            if sends == 1 {
                Ok(refusal())
            } else {
                Err(Fault::Closed)
            }
        });
        assert!(matches!(fault, Err(Fault::Closed)) && sends == 2, "an unknown outcome stands");
    }

    #[test]
    fn the_rules_a_wrapped_refusal_carried_come_with_the_answer() {
        let after = |answer: Response| {
            let mut answers = vec![answer, wrapped(CROWN_RULES_AT, refusal())];
            answers.push(wrapped("the rules", refusal()));
            step_down(7, |_| Ok(answers.pop().unwrap())).unwrap()
        };
        for answer in [Response::Ok, wrapped(CROWN_RULES_AT, Response::Ok)] {
            let Response::CrownRules { rules, inner, .. } = after(answer) else { panic!() };
            assert_eq!(rules, "the rules");
            assert!(matches!(*inner, Response::Ok), "one wrapper, not two");
        }
        let Response::CrownRules { rules, .. } = after(wrapped("newer rules", Response::Ok)) else {
            panic!()
        };
        assert_eq!(rules, "newer rules");
    }
}
