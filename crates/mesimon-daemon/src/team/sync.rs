//! The one thread that talks to the relay. It holds a client and a
//! credential, runs each job in order, and reports every result back to the
//! writer through `report`. It decides nothing: which jobs run, and what a
//! result means, is the writer's.
use mesimon_team::relay::{RelayClient, RelayEndpoint};
use mesimon_team::wire::{Credential, ErrorCode, Request, Response};
use std::sync::mpsc::{channel, Receiver, Sender};

/// What a job was for, so its result can be routed. `Put` carries the
/// operation id (hex) so the outbox entry can be found.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Tag {
    SignIn,
    /// An access code on a signed-in device (T-515).
    Redeem,
    /// When this device's grant ends (T-522).
    Grant,
    Share,
    Keys,
    Invite,
    Join,
    /// By the removed device (hex): one in flight each (T-1627), so a
    /// second removal is never dropped behind the first.
    Revoke(String),
    Unshare,
    Leave,
    Boards,
    Members,
    Head,
    Sync,
    MyKeys,
    Put(String),
    /// A rotation's `PutKeys` (A3): its answer promotes or drops the
    /// staged key.
    Rotate,
    /// What the relay serves of the seat's contract (T-1612).
    Capabilities,
    MintLink,
    ClaimLink,
    /// A confirmation, by the claimer's device id (hex).
    ConfirmLink(String),
    SeatDevices,
    ReleaseSeatDevice,
    /// This computer letting itself go from its seat on sign-out: best
    /// effort, its answer read by no one.
    ReleaseSelf,
    /// By the sibling's Remote Control board and the browser (hex): one in
    /// flight per pair (T-1627).
    RevokeControlPeer(String, String),
    /// The seat vault's put, by operation id (hex): a compare-and-swap of
    /// its own, never the outbox, whose wraps differ at every seal.
    Vault(String),
}

pub enum Job {
    /// (Re)build the client. `credential` is what later calls carry.
    Connect {
        endpoint: RelayEndpoint,
        credential: Option<Credential>,
    },
    Call {
        tag: Tag,
        request: Request,
    },
    /// Try a candidate without changing the connection used by board jobs.
    SignIn {
        endpoint: RelayEndpoint,
        credential: Option<Credential>,
        request: Request,
    },
}

pub struct Done {
    pub tag: Tag,
    pub result: Result<Response, ErrorCode>,
}

/// Start the executor. `report` is called on the executor's thread with
/// every result; the caller forwards it to the writer as a message.
pub fn spawn(report: impl Fn(Done) + Send + 'static) -> Sender<Job> {
    let (tx, rx) = channel::<Job>();
    std::thread::spawn(move || run(rx, report));
    tx
}

fn run(rx: Receiver<Job>, report: impl Fn(Done)) {
    let mut client: Option<RelayClient> = None;
    let mut credential: Option<Credential> = None;
    for job in rx {
        match job {
            Job::Connect { endpoint, credential: c } => {
                client = RelayClient::new(endpoint).ok();
                credential = c;
            }
            Job::Call { tag, request } => {
                let result = match &client {
                    Some(client) => client.call(credential.as_ref(), request),
                    None => Err(ErrorCode::Unavailable),
                };
                report(Done { tag, result });
            }
            Job::SignIn { endpoint, credential, request } => {
                let result = RelayClient::new(endpoint)
                    .map_err(|_| ErrorCode::Unavailable)
                    .and_then(|client| client.call(credential.as_ref(), request));
                report(Done { tag: Tag::SignIn, result });
            }
        }
    }
}
