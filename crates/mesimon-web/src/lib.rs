//! Small browser facade over the same Rust crypto the host uses.
use mesimon_team::{
    control::{self, Auth, Channel, Envelope, Registration, Welcome, Wire},
    crypto::{BoardId, DeviceKeys, DevicePublic, ObjectId},
    hex,
    invite::InviteCode,
    wire::Credential,
};
use serde::Deserialize;
use wasm_bindgen::prelude::*;

fn error() -> JsValue {
    JsValue::from_str("identity, pairing, or encrypted message did not verify")
}
/// What a browser keeps of a host to reach it again (T-1620): the host's
/// keys, its Remote Control board and this browser's grant there. A saved
/// `Welcome` reads as one, and so does a sibling computer's compact pin
/// from the board reply's `peer_hosts`: `{ board, grant, host: { sign, kex } }`.
#[derive(Deserialize)]
struct Pin {
    host: DevicePublic,
    board: BoardId,
    grant: BoardId,
}
fn pin(text: &str) -> Result<Pin, JsValue> {
    serde_json::from_str(text).map_err(|_| error())
}
#[wasm_bindgen]
pub struct Browser {
    keys: DeviceKeys,
    channel: Option<Channel>,
    challenge: Option<ObjectId>,
}
#[wasm_bindgen]
impl Browser {
    #[wasm_bindgen(constructor)]
    pub fn new(seed: Option<String>) -> Result<Browser, JsValue> {
        let keys = match seed {
            Some(s) => DeviceKeys::from_seed(hex::decode::<32>(&s).ok_or_else(error)?),
            None => DeviceKeys::generate(),
        };
        Ok(Self { keys, channel: None, challenge: None })
    }
    pub fn seed(&self) -> String {
        hex::encode(self.keys.seed())
    }
    pub fn auth(&self, credential: Option<String>, name: String) -> Result<String, JsValue> {
        let auth = match credential {
            Some(c) => {
                Auth { credential: Some(Credential::parse(&c).ok_or_else(error)?), register: None }
            }
            None => Auth {
                credential: None,
                register: Some(Registration { name, public: self.keys.public() }),
            },
        };
        serde_json::to_string(&auth).map_err(|_| error())
    }
    pub fn pair(&mut self, code: String) -> Result<String, JsValue> {
        let code = InviteCode::parse(&code).map_err(|_| error())?;
        let challenge = ObjectId::random();
        self.challenge = Some(challenge);
        serde_json::to_string(&Wire::Pair {
            challenge,
            hash: hex::encode(&code.secret_hash()),
            public: self.keys.public(),
            proof: hex::encode(&code.proof(&self.keys.public())),
        })
        .map_err(|_| error())
    }
    pub fn connect(&mut self, pin: String) -> Result<String, JsValue> {
        let w = self::pin(&pin)?;
        let challenge = ObjectId::random();
        self.challenge = Some(challenge);
        serde_json::to_string(&Wire::Connect {
            challenge,
            host: w.host.id(),
            board: w.board,
            public: self.keys.public(),
        })
        .map_err(|_| error())
    }
    pub fn accept(
        &mut self,
        welcome: String,
        code: Option<String>,
        pin: Option<String>,
    ) -> Result<String, JsValue> {
        let w: Welcome = serde_json::from_str(&welcome).map_err(|_| error())?;
        if self.challenge.take() != Some(w.connection) {
            return Err(error());
        }
        match (code, pin) {
            (Some(code), None) => {
                if !InviteCode::parse(&code).map_err(|_| error())?.names_owner(&w.host) {
                    return Err(error());
                }
            }
            (None, Some(pin)) => {
                let old = self::pin(&pin)?;
                if old.host != w.host || old.board != w.board || old.grant != w.grant {
                    return Err(error());
                }
            }
            _ => return Err(error()),
        }
        let (channel, ready) = Channel::client(&w, &self.keys).map_err(|_| error())?;
        self.channel = Some(channel);
        serde_json::to_string(&ready).map_err(|_| error())
    }
    pub fn packet(&mut self, command: String) -> Result<String, JsValue> {
        let body = serde_json::from_str(&command).map_err(|_| error())?;
        let record =
            self.channel.as_mut().ok_or_else(error)?.seal(&self.keys, body).map_err(|_| error())?;
        serde_json::to_string(&Wire::Packet { peer: String::new(), record }).map_err(|_| error())
    }
    /// Seal a ticket for the host's mailbox (T-497): a fresh key wrapped to
    /// the host this browser pinned at pairing, and the body under it.
    pub fn mail(&self, pin: String, body: String) -> Result<String, JsValue> {
        let w = self::pin(&pin)?;
        let body = serde_json::from_str(&body).map_err(|_| error())?;
        let envelope =
            control::seal_mail(w.board, w.grant, &self.keys, &w.host, body).map_err(|_| error())?;
        serde_json::to_string(&envelope).map_err(|_| error())
    }
    /// Open the host's receipt for one of this browser's envelopes. The pin
    /// is what makes it the host's word rather than the relay's.
    pub fn receipt(&self, pin: String, receipt: String) -> Result<String, JsValue> {
        let w = self::pin(&pin)?;
        let receipt: Envelope = serde_json::from_str(&receipt).map_err(|_| error())?;
        let body = control::open_receipt(w.board, w.grant, &receipt, &self.keys, &w.host)
            .map_err(|_| error())?;
        serde_json::to_string(&body).map_err(|_| error())
    }
    /// Open one item of this browser's shelf (T-698): what its host left
    /// at the relay to read while away. The pin makes it the host's copy;
    /// the relay can only serve it late or not at all.
    pub fn shelf(&self, pin: String, item: String) -> Result<String, JsValue> {
        let w = self::pin(&pin)?;
        let item: Envelope = serde_json::from_str(&item).map_err(|_| error())?;
        let body = control::open_shelf(w.board, w.grant, &item, &self.keys, &w.host)
            .map_err(|_| error())?;
        serde_json::to_string(&body).map_err(|_| error())
    }
    pub fn open(&mut self, packet: String) -> Result<String, JsValue> {
        let Wire::Packet { record, .. } = serde_json::from_str(&packet).map_err(|_| error())?
        else {
            return Err(error());
        };
        let body = self.channel.as_mut().ok_or_else(error)?.open(&record).map_err(|_| error())?;
        serde_json::to_string(&body).map_err(|_| error())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Host {
        keys: DeviceKeys,
        board: BoardId,
        grant: BoardId,
    }
    impl Host {
        fn new() -> Self {
            Self {
                keys: DeviceKeys::generate(),
                board: BoardId::random(),
                grant: BoardId::random(),
            }
        }
        /// The host's half of a connection, to the challenge `connect` sent.
        fn welcome(&self, browser: &Browser, connect: &str) -> Welcome {
            let Wire::Connect { challenge, host, board, public } =
                serde_json::from_str(connect).unwrap()
            else {
                panic!("connect")
            };
            assert_eq!((host, board, public), (self.keys.id(), self.board, browser.keys.public()));
            let (_, welcome) = Channel::host(
                self.board,
                self.grant,
                ObjectId::random(),
                public,
                &self.keys,
                serde_json::json!({ "id": 0 }),
                challenge,
            )
            .unwrap();
            welcome
        }
        /// What a sibling's board reply hands a page for this host (T-1620).
        fn compact(&self) -> String {
            serde_json::json!({
                "board": self.board,
                "grant": self.grant,
                "host": { "sign": hex::encode(&self.keys.public().sign),
                          "kex": hex::encode(&self.keys.public().kex) },
                "relay": null,
            })
            .to_string()
        }
    }

    /// A pin saved before T-1620 is a whole `Welcome`; a sibling's is its
    /// three facts. Each connects, verifies the host's welcome and opens
    /// what the host shelved, alike.
    #[test]
    fn a_saved_welcome_and_a_compact_pin_verify_alike() {
        let host = Host::new();
        let mut browser = Browser::new(None).unwrap();
        let connect = browser.connect(host.compact()).unwrap();
        let first = host.welcome(&browser, &connect);
        let legacy = serde_json::to_string(&first).unwrap();
        for pin in [legacy, host.compact()] {
            let connect = browser.connect(pin.clone()).unwrap();
            let welcome = serde_json::to_string(&host.welcome(&browser, &connect)).unwrap();
            browser.accept(welcome, None, Some(pin.clone())).unwrap();

            let slot = control::shelf_slot(host.grant, "board");
            let body = serde_json::json!({ "at": 1, "held": "board" });
            let item = control::seal_shelf(
                host.board,
                host.grant,
                slot,
                &host.keys,
                &browser.keys.public(),
                body.clone(),
            )
            .unwrap();
            let opened = browser.shelf(pin.clone(), serde_json::to_string(&item).unwrap()).unwrap();
            assert_eq!(serde_json::from_str::<serde_json::Value>(&opened).unwrap(), body);

            let letter = browser.mail(pin.clone(), r#"{"ticket":"t"}"#.into()).unwrap();
            let envelope: Envelope = serde_json::from_str(&letter).unwrap();
            let read = control::open_mail(
                host.board,
                host.grant,
                &envelope,
                &host.keys,
                &browser.keys.public(),
            )
            .unwrap();
            assert_eq!(read, serde_json::json!({ "ticket": "t" }));
            let answer = control::seal_receipt(
                host.board,
                host.grant,
                envelope.id,
                &host.keys,
                &browser.keys.public(),
                serde_json::json!({ "filed": true }),
            )
            .unwrap();
            let got = browser.receipt(pin, serde_json::to_string(&answer).unwrap()).unwrap();
            assert_eq!(got, r#"{"filed":true}"#);
        }
    }

    /// A pin names its host's keys: one carrying another host's would make
    /// the host's welcome its word, so the facts must all be there.
    #[test]
    fn a_pin_needs_the_host_board_and_grant() {
        let host = Host::new();
        let compact: serde_json::Value = serde_json::from_str(&host.compact()).unwrap();
        assert!(serde_json::from_value::<Pin>(compact.clone()).is_ok(), "unknown fields are fine");
        for missing in ["board", "grant", "host"] {
            let mut cut = compact.clone();
            cut.as_object_mut().unwrap().remove(missing);
            assert!(serde_json::from_value::<Pin>(cut).is_err(), "{missing}");
        }
    }
}
