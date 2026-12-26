// SPDX-License-Identifier: AGPL-3.0-or-later

//! What a device does when its server lies (docs/security/e2ee.md §2): nothing it says makes a device
//! send an encrypted workspace readable, seal it with another key, or take what nobody signed.

#![allow(clippy::unwrap_used)]

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use drusite_crdt::{Page, VersionVector};
use drusite_e2ee::identity::{AccountKeys, EncryptionPublic, KeyChange, SigningKeyPair};
use drusite_e2ee::wrap::{WrapPurpose, chain_seal, container_context, wrap_key};
use drusite_e2ee::{OsRandom, SymKey};
use drusite_model::PageId;
use drusite_proto::server_message::Body;
use drusite_proto::{
    ClientMessage, ContainerKey, DocKind as WireKind, Entry, ErrorCode, KeyWork, ServerMessage,
    Subscribed, TurnedOff, Updates, client_message,
};
use serde_json::{Value, json};
use uuid::Uuid;

use super::SyncError;
use crate::api::{Command, E2eeStatus, Edit, Response};
use crate::{Core, StoreKey};

const USER: Uuid = Uuid::from_u128(0x0193_f2a0_0000_7000_8000_0000_0000_00aa);
const DEVICE: Uuid = Uuid::from_u128(0x0193_f2a0_0000_7000_8000_0000_0000_00d1);

struct Device {
    core: Core,
    /// What it sent the server to set encryption up.
    account: Value,
    _dir: tempfile::TempDir,
}

/// A new value each time, as in use: nothing here depends on which.
fn random<const N: usize>() -> [u8; N] {
    let mut out = [0; N];
    getrandom::fill(&mut out).unwrap();
    out
}

fn bytes(v: &Value) -> Vec<u8> {
    B64.decode(v.as_str().unwrap()).unwrap()
}

impl Device {
    /// A device that made its account's keys.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let core =
            Core::open(dir.path(), &StoreKey::generate().unwrap(), Box::new(|_| {})).unwrap();
        let mut d = Self {
            core,
            account: Value::Null,
            _dir: dir,
        };
        let Response::E2eeSetUp { body, .. } = d.run(Command::E2eeSetUp {
            user: USER.to_string(),
            device: DEVICE.to_string(),
            reset_from: None,
        }) else {
            panic!()
        };
        d.account = serde_json::from_str(&body).unwrap();
        d.core.set_account_user(&USER.to_string()).unwrap();
        d
    }

    /// The same, with an encrypted workspace open, a page in it with `text`, and both on the server.
    fn sealed(text: &str) -> (Self, Uuid, PageId) {
        let mut d = Self::new();
        d.run(Command::CreateWorkspace {
            name: "Secrets".into(),
            icon: String::new(),
            encrypted: true,
        });
        let ws = *d.core.workspace_id().as_uuid();
        let page = d.page("Plans", text);
        d.core.sync_start().unwrap();
        d.accept(ws);
        d.accept(*page.as_uuid());
        (d, ws, page)
    }

    fn run(&mut self, command: Command) -> Response {
        self.core.handle(command).unwrap()
    }

    fn page(&mut self, title: &str, text: &str) -> PageId {
        let Response::PageCreated { page } = self.run(Command::CreatePage {
            parent: None,
            title: title.into(),
            placed: false,
        }) else {
            panic!()
        };
        self.write(page.id, text);
        page.id
    }

    fn write(&mut self, page: PageId, text: &str) {
        let Response::Opened { view } = self.run(Command::OpenPage { page }) else {
            panic!()
        };
        self.run(Command::Edit {
            page,
            edits: vec![Edit::InsertText {
                block: view.blocks[0].id,
                pos: 0,
                text: text.into(),
            }],
        });
        self.run(Command::ClosePage { page });
    }

    fn text(&self, page: PageId) -> String {
        self.core
            .store
            .load_page(page)
            .unwrap()
            .0
            .blocks()
            .unwrap()
            .iter()
            .map(drusite_model::Block::text)
            .collect()
    }

    fn receive(&mut self, body: Body) -> Result<Vec<ClientMessage>, SyncError> {
        self.core.sync_receive(ServerMessage::new(body))
    }

    /// The server takes a sealed document from this device.
    fn accept(&mut self, doc: Uuid) -> Vec<ClientMessage> {
        self.receive(subscribed(doc, true, true)).unwrap()
    }

    /// `key` wrapped to this account, as anyone can.
    fn wrap(&self, container: Uuid, epoch: u32, key: &SymKey) -> ContainerKey {
        ContainerKey {
            container: container.as_bytes().to_vec(),
            epoch,
            account_version: 1,
            wrapped: wrap_key(
                &EncryptionPublic::from_bytes(&bytes(&self.account["encryptionPublic"])).unwrap(),
                WrapPurpose::ContainerToMember,
                &container_context(container.as_bytes(), epoch, USER.as_bytes(), 1),
                key,
                &mut OsRandom,
            )
            .unwrap(),
            chain: Vec::new(),
            user: Vec::new(),
        }
    }

    fn keys(&mut self, ws: Uuid, keys: Vec<ContainerKey>) -> Result<Vec<ClientMessage>, SyncError> {
        self.receive(Body::Updates(Updates {
            doc: ws.as_bytes().to_vec(),
            encrypted: true,
            keys,
            ..Default::default()
        }))
    }

    /// The server's record of the account, listing `devices` as `(ID, certificate)`.
    fn record(&self, recovery: &Value, devices: &[(Uuid, Value)]) -> String {
        json!({
            "user": USER, "thisDevice": DEVICE,
            "keys": {
                "version": 1,
                "signingPublic": self.account["signingPublic"],
                "encryptionPublic": self.account["encryptionPublic"],
                "sealedPrivate": self.account["sealedPrivate"],
                "recoveryPublic": recovery,
                "rootWrappedRecovery": self.account["rootWrappedRecovery"],
                "device": self.account["devices"][0],
                "devices": devices.iter()
                    .map(|(d, c)| json!({ "device": d, "certificate": c }))
                    .collect::<Vec<_>>(),
            }
        })
        .to_string()
    }
}

fn subscribed(doc: Uuid, created: bool, encrypted: bool) -> Body {
    Body::Subscribed(Subscribed {
        doc: doc.as_bytes().to_vec(),
        head_seq: 1,
        created,
        writable: true,
        encrypted,
        ..Default::default()
    })
}

fn standard(doc: Uuid) -> Body {
    Body::Error(drusite_proto::Error {
        code: ErrorCode::Standard as i32,
        message: "not sealed".into(),
        doc: doc.as_bytes().to_vec(),
        push_id: 0,
        version: Vec::new(),
    })
}

/// Everything in `messages` a server could read: what isn't a sealed entry.
fn readable(messages: &[ClientMessage]) -> usize {
    messages
        .iter()
        .filter(|m| {
            let sent = match &m.body {
                Some(client_message::Body::Push(p)) => &p.update,
                Some(client_message::Body::Subscribe(s)) if !s.create.is_empty() => &s.create,
                _ => return false,
            };
            drusite_e2ee::entry::ParsedEntry::parse(sent).is_err()
        })
        .count()
}

#[test]
fn the_servers_word_doesnt_make_a_sealed_page_readable() {
    let (mut mac, ws, page) = Device::sealed("the password is marmalade");
    let doc = *page.as_uuid();

    // "It isn't sealed here": no, and for the workspace itself, that's the end of it.
    assert_eq!(mac.receive(standard(doc)).unwrap(), []);
    assert!(matches!(
        mac.receive(standard(ws)),
        Err(SyncError::NotTurnedOff)
    ));
    mac.write(page, "more: ");
    assert_eq!(readable(&mac.core.sync_outgoing().unwrap()), 0);

    // On a new connection, the same said with a subscription's answer, holding nothing.
    let first = mac.core.sync_start().unwrap();
    assert_eq!(readable(&first), 0);
    mac.receive(subscribed(ws, false, true)).unwrap();
    let mut out = mac.core.sync_outgoing().unwrap();
    out.extend(mac.receive(subscribed(doc, false, false)).unwrap());
    out.extend(mac.core.sync_outgoing().unwrap());
    assert_eq!(readable(&out), 0);

    // Nor does it take an update nobody signed.
    let mut forged = mac.core.store.load_page(page).unwrap().0;
    let before = forged.version();
    let block = forged.order()[0];
    forged.insert_text(block, 0, "FORGED ").unwrap();
    let update = Entry {
        seq: 9,
        data: forged.export_updates(&before).unwrap(),
        snapshot: false,
    };
    mac.receive(Body::Updates(Updates {
        doc: doc.as_bytes().to_vec(),
        entries: vec![update],
        ..Default::default()
    }))
    .unwrap();
    assert!(!mac.text(page).contains("FORGED"));
}

#[test]
fn a_conversion_back_needs_proof_from_someone_with_the_key() {
    let (mut mac, ws, page) = Device::sealed("the password is marmalade");
    let blob = {
        let Response::Attachment { .. } = mac.run(Command::AddAttachment {
            name: "a.txt".into(),
            mime: "text/plain".into(),
            data: "aGk=".into(),
        }) else {
            panic!()
        };
        crate::attachments::blob_id(b"hi")
    };

    // The server says an owner turned encryption off: nothing is converted, no file goes readable,
    // and the workspace stays encrypted.
    mac.core.conversion_started("decrypting").unwrap();
    assert_eq!(mac.core.conversion_batch(20, None).unwrap(), None);
    assert_ne!(
        mac.core.attachment_for_upload(&blob).unwrap().as_deref(),
        Some(&b"hi"[..])
    );
    mac.core.conversion_finished(false).unwrap();
    assert!(mac.core.encrypted_here());

    // A proof made with another key says nothing either.
    let forged = drusite_e2ee::proof::prove(
        ws.as_bytes(),
        &random(),
        &[(1, SymKey::from_bytes(random()))],
    );
    assert!(!mac.core.turned_off(Some(&B64.encode(&forged))).unwrap());
    mac.receive(Body::TurnedOff(TurnedOff {
        proofs: vec![forged],
    }))
    .unwrap();
    assert_eq!(mac.receive(standard(*page.as_uuid())).unwrap(), []);

    // One made with the workspace's, by another device of its people, does.
    let (_, key) = crate::e2ee::newest_key(&mac.core.store, &ws).unwrap();
    let proof = drusite_e2ee::proof::prove(ws.as_bytes(), &random(), &[(1, key)]);
    mac.receive(Body::TurnedOff(TurnedOff {
        proofs: vec![proof.clone()],
    }))
    .unwrap();
    let again = mac.receive(standard(*page.as_uuid())).unwrap();
    assert!(matches!(
        &again[..],
        [ClientMessage { body: Some(client_message::Body::Subscribe(s)) }] if !s.encrypted
    ));
    assert!(mac.core.turned_off(None).unwrap());

    // Turned on again, that proof is spent.
    mac.core.conversion_started("encrypting").unwrap();
    assert!(!mac.core.turned_off(Some(&B64.encode(&proof))).unwrap());
    assert_eq!(
        mac.receive(standard(ws)).unwrap_err().to_string(),
        super::NOT_TURNED_OFF
    );
}

/// What was on its way, sealed, when encryption was turned off comes after. It doesn't make the
/// workspace encrypted again: nothing could show any more that it isn't, and it would never sync.
#[test]
fn what_comes_late_doesnt_turn_encryption_on_again() {
    let (mut mac, ws, page) = Device::sealed("the plans");
    mac.core.begin_decryption().unwrap();
    mac.core.conversion_started("decrypting").unwrap();
    mac.core
        .conversion_done(&[ws, *page.as_uuid()], &[])
        .unwrap();
    mac.core.conversion_finished(false).unwrap();
    assert!(!mac.core.encrypted_here());

    let late = |mac: &mut Device| {
        for doc in [ws, *page.as_uuid()] {
            let updates = Updates {
                doc: doc.as_bytes().to_vec(),
                encrypted: true,
                entries: vec![Entry {
                    seq: 9,
                    data: vec![1; 40],
                    snapshot: false,
                }],
                ..Default::default()
            };
            mac.receive(Body::Updates(updates)).unwrap();
            mac.receive(subscribed(doc, false, true)).unwrap();
        }
    };
    // Before it asks for them again, and after.
    late(&mut mac);
    mac.core.sync_outgoing().unwrap();
    late(&mut mac);
    assert!(!mac.core.encrypted_here());
    assert_eq!(mac.core.quarantined, 0);
    // It goes on, readable, from what the server has.
    let list = mac.core.workspace.version();
    let (_, text) = mac.core.page_snapshot(page).unwrap().unwrap();
    for (doc, version) in [(ws, list), (*page.as_uuid(), text)] {
        mac.receive(Body::Subscribed(Subscribed {
            doc: doc.as_bytes().to_vec(),
            head_seq: 1,
            writable: true,
            version: version.encode(),
            ..Default::default()
        }))
        .unwrap();
    }
    mac.write(page, "more of ");
    let sent = mac.core.sync_outgoing().unwrap();
    assert!(readable(&sent) > 0, "the edit goes up: {sent:?}");
}

/// A standard workspace on the server, with a page in it, just asked for again: nothing's answered.
fn asked_for(text: &str) -> (Device, Uuid, PageId) {
    let mut mac = Device::new();
    let ws = *mac.core.workspace_id().as_uuid();
    let page = mac.page("Plans", text);
    mac.core.sync_start().unwrap();
    for doc in [ws, *page.as_uuid()] {
        mac.receive(subscribed(doc, true, false)).unwrap();
    }
    mac.core.sync_start().unwrap();
    (mac, ws, page)
}

/// The server answers everything it's asked, in order. An answer to what this device asked before
/// its documents were sealed isn't the server saying they aren't.
#[test]
fn an_answer_from_before_a_document_was_sealed_ends_nothing() {
    let (mut mac, ws, page) = asked_for("the plans");
    mac.core.begin_encryption().unwrap();
    mac.core.conversion_started("encrypting").unwrap();
    mac.core
        .conversion_done(&[ws, *page.as_uuid()], &[])
        .unwrap();
    mac.core.sync_outgoing().unwrap();
    for doc in [ws, *page.as_uuid()] {
        assert_eq!(mac.receive(subscribed(doc, false, false)).unwrap(), []);
        mac.receive(subscribed(doc, false, true)).unwrap();
    }
    mac.write(page, "more of ");
    let sent = mac.core.sync_outgoing().unwrap();
    assert!(!push_ids(&sent).is_empty());
    assert_eq!(readable(&sent), 0);

    // Said of what it did ask for sealed, it is.
    mac.core.sync_start().unwrap();
    assert!(matches!(
        mac.receive(subscribed(ws, false, false)),
        Err(SyncError::NotTurnedOff)
    ));
}

fn push_ids(messages: &[ClientMessage]) -> Vec<u64> {
    messages
        .iter()
        .filter_map(|m| match &m.body {
            Some(client_message::Body::Push(p)) => Some(p.push_id),
            _ => None,
        })
        .collect()
}

fn refused(doc: Uuid, push_id: u64, code: ErrorCode) -> Body {
    Body::Error(drusite_proto::Error {
        code: code as i32,
        message: "no".into(),
        doc: doc.as_bytes().to_vec(),
        push_id,
        version: Vec::new(),
    })
}

/// Nor does a refusal of what it sent before.
#[test]
fn a_refusal_from_before_a_document_was_asked_for_again_doesnt_stop_it() {
    let (mut mac, ws, page) = Device::sealed("the plans");
    let doc = *page.as_uuid();
    mac.write(page, "more of ");
    let before = push_ids(&mac.core.sync_outgoing().unwrap());
    assert_eq!(before.len(), 1);
    mac.core.begin_decryption().unwrap();
    mac.core.conversion_started("decrypting").unwrap();
    mac.core.conversion_done(&[ws, doc], &[]).unwrap();
    mac.core.conversion_finished(false).unwrap();
    mac.core.sync_outgoing().unwrap();
    let list = mac.core.workspace.version();
    let (_, text) = mac.core.page_snapshot(page).unwrap().unwrap();
    for (d, version) in [(ws, list), (doc, text)] {
        mac.receive(Body::Subscribed(Subscribed {
            doc: d.as_bytes().to_vec(),
            head_seq: 2,
            writable: true,
            version: version.encode(),
            ..Default::default()
        }))
        .unwrap();
    }
    mac.receive(refused(doc, before[0], ErrorCode::BadEntry))
        .unwrap();
    mac.write(page, "even ");
    let sent = push_ids(&mac.core.sync_outgoing().unwrap());
    assert_eq!(sent.len(), 1, "it still goes up");

    // A refusal of what it sent since does.
    mac.receive(refused(doc, sent[0], ErrorCode::InvalidUpdate))
        .unwrap();
    mac.write(page, "and ");
    assert!(push_ids(&mac.core.sync_outgoing().unwrap()).is_empty());
}

/// The server says what it has as it begins to answer, and may send something newer before it's
/// done. This device doesn't take that for something the server lacks: sealed, it would send
/// someone else's change as its own, which is refused.
#[test]
fn what_the_server_just_sent_isnt_sent_back() {
    let (mut mac, _, page) = asked_for("the plans");
    let doc = *page.as_uuid();
    let mut theirs = mac.core.store.load_page(page).unwrap().0;
    let before = theirs.version();
    let block = theirs.order()[0];
    theirs.insert_text(block, 0, "Bob: ").unwrap();
    mac.receive(Body::Updates(Updates {
        doc: doc.as_bytes().to_vec(),
        entries: vec![Entry {
            seq: 2,
            data: theirs.export_updates(&before).unwrap(),
            snapshot: false,
        }],
        ..Default::default()
    }))
    .unwrap();
    let sent = mac
        .receive(Body::Subscribed(Subscribed {
            doc: doc.as_bytes().to_vec(),
            head_seq: 2,
            writable: true,
            version: before.encode(),
            ..Default::default()
        }))
        .unwrap();
    assert!(push_ids(&sent).is_empty());
    let state = mac.core.store.sync_state(&doc.to_string()).unwrap();
    assert!(state.server_vv.includes_vv(&theirs.version()));
}

/// A device that has it wrong already gets out of it: refused, it asks for all of the document
/// again, once, and goes on from what came.
#[test]
fn a_sealed_document_refused_is_fetched_again_once() {
    let (mut mac, _, page) = Device::sealed("the plans");
    let doc = *page.as_uuid();
    let refuse = |mac: &mut Device| {
        mac.write(page, "more of ");
        let sent = push_ids(&mac.core.sync_outgoing().unwrap());
        assert_eq!(sent.len(), 1);
        mac.receive(refused(doc, sent[0], ErrorCode::BadEntry))
            .unwrap()
    };
    let again = refuse(&mut mac);
    assert!(matches!(
        &again[..],
        [ClientMessage { body: Some(client_message::Body::Subscribe(s)) }]
            if s.encrypted && s.after_seq == 0 && s.doc == doc.as_bytes()
    ));
    let sent = mac.receive(subscribed(doc, false, true)).unwrap();
    assert_eq!(push_ids(&sent).len(), 1, "what the server lacks goes up");
    mac.receive(Body::Ack(drusite_proto::Ack {
        doc: doc.as_bytes().to_vec(),
        push_id: push_ids(&sent)[0],
        seq: 2,
        ..Default::default()
    }))
    .unwrap();
    assert_eq!(refuse(&mut mac), []);
}

/// A file goes up as it's kept now: sealed under its sealed name, or readable under its own, and
/// never one under the other's, which the server refuses for good.
#[test]
fn files_go_up_readable_once_encryption_is_off() {
    let (mut mac, ws, page) = Device::sealed("the plans");
    mac.run(Command::AddAttachment {
        name: "a.txt".into(),
        mime: "text/plain".into(),
        data: "aGk=".into(),
    });
    let blob = crate::attachments::blob_id(b"hi");
    let goes = |mac: &mut Device| {
        assert_eq!(
            mac.core.attachments_to_upload().unwrap(),
            std::slice::from_ref(&blob)
        );
        let address = mac.core.attachment_address(&blob).unwrap();
        let bytes = mac.core.attachment_for_upload(&blob).unwrap().unwrap();
        assert_eq!(address, crate::attachments::blob_id(&bytes));
        address == blob
    };
    assert!(!goes(&mut mac));
    mac.core.begin_decryption().unwrap();
    mac.core.conversion_started("decrypting").unwrap();
    assert!(goes(&mut mac));
    mac.core
        .conversion_done(&[ws, *page.as_uuid()], &[])
        .unwrap();
    mac.core.conversion_finished(false).unwrap();
    assert!(goes(&mut mac));
}

/// A page can come before its files. One the server didn't have then is asked for again before its
/// page is converted: converted without it, nobody could get it any more.
#[test]
fn a_file_that_wasnt_there_is_asked_for_again_before_its_page_is_converted() {
    let (mut mac, ws, page) = asked_for("the plans");
    let blob = crate::attachments::blob_id(b"Bob's");
    let doc = *page.as_uuid();
    let mut theirs = mac.core.store.load_page(page).unwrap().0;
    let before = theirs.version();
    theirs
        .set_kind(
            theirs.order()[0],
            &drusite_model::BlockKind::Attachment {
                blob: blob.clone(),
                name: "bob.png".into(),
                mime: "image/png".into(),
                size: 5,
                sealed: None,
            },
        )
        .unwrap();
    mac.receive(Body::Updates(Updates {
        doc: doc.as_bytes().to_vec(),
        entries: vec![Entry {
            seq: 2,
            data: theirs.export_updates(&before).unwrap(),
            snapshot: false,
        }],
        ..Default::default()
    }))
    .unwrap();
    mac.core.attachment_unavailable(&blob);

    mac.core.begin_encryption().unwrap();
    mac.core.conversion_started("encrypting").unwrap();
    mac.core.sync_outgoing().unwrap();
    let list = mac.core.workspace.version();
    for (d, version) in [(ws, list), (doc, theirs.version())] {
        let mut state = mac.core.store.sync_state(&d.to_string()).unwrap();
        state.server_seq = 2;
        mac.core
            .store
            .set_sync_state(&d.to_string(), &state)
            .unwrap();
        // What it asked before encryption was being turned on, and since.
        for _ in 0..2 {
            mac.receive(Body::Subscribed(Subscribed {
                doc: d.as_bytes().to_vec(),
                head_seq: 2,
                writable: true,
                version: version.encode(),
                ..Default::default()
            }))
            .unwrap();
        }
    }
    let converts = |mac: &mut Device| {
        let batch = mac.core.conversion_batch(20, None).unwrap().unwrap();
        let docs = batch["docs"].as_array().unwrap().clone();
        docs.iter().any(|d| d["doc"] == doc.to_string())
    };
    assert!(!converts(&mut mac));
    assert_eq!(mac.core.attachments_wanted(), std::slice::from_ref(&blob));
    // It's there by now, or it isn't: then the page goes on without it.
    mac.core.attachment_unavailable(&blob);
    assert!(converts(&mut mac));
}

/// The browser converts nothing itself: that the workspace is standard again it hears from the
/// server's list, and believes once it has checked the proof.
#[test]
fn a_listing_ends_encryption_only_with_proof() {
    let (mut mac, ws, _) = Device::sealed("the plans");
    let id = mac.core.workspace_id();
    mac.core.workspace_listed(id, false).unwrap();
    assert!(mac.core.encrypted_here());

    let (_, key) = crate::e2ee::newest_key(&mac.core.store, &ws).unwrap();
    let proof = drusite_e2ee::proof::prove(ws.as_bytes(), &random(), &[(1, key)]);
    assert!(mac.core.turned_off(Some(&B64.encode(&proof))).unwrap());
    // Still being converted: the server lists it encrypted.
    mac.core.workspace_listed(id, true).unwrap();
    assert!(mac.core.encrypted_here());
    mac.core.workspace_listed(id, false).unwrap();
    assert!(!mac.core.encrypted_here());
}

#[test]
fn a_page_made_while_encryption_is_turned_on_never_goes_readable() {
    let mut mac = Device::new();
    let ws = *mac.core.workspace_id().as_uuid();
    let old = mac.page("Old", "written before");
    mac.core.sync_start().unwrap();
    mac.receive(subscribed(ws, true, false)).unwrap();
    mac.receive(subscribed(*old.as_uuid(), true, false))
        .unwrap();
    mac.core.begin_encryption().unwrap();
    mac.core.conversion_started("encrypting").unwrap();

    let new = mac.page("New", "written after");
    let out = mac.core.sync_outgoing().unwrap();
    let of = |doc: PageId| {
        out.iter()
            .find_map(|m| match &m.body {
                Some(client_message::Body::Subscribe(s)) if s.doc == doc.as_uuid().as_bytes() => {
                    Some(s.encrypted)
                }
                _ => None,
            })
            .unwrap()
    };
    // The old one was readable already, until its turn; the new one is offered sealed, whatever the
    // server says of it.
    assert!(!of(old) && of(new));
    assert_eq!(mac.receive(standard(*new.as_uuid())).unwrap(), []);
    // And the old one, once sealed, stays so.
    mac.core.conversion_done(&[*old.as_uuid()], &[]).unwrap();
    assert_eq!(readable(&mac.core.sync_outgoing().unwrap()), 0);
    assert_eq!(mac.receive(standard(*old.as_uuid())).unwrap(), []);
}

#[test]
fn a_workspace_that_isnt_open_stays_sealed_too() {
    let (mut mac, ws, page) = Device::sealed("the password is marmalade");
    mac.core.sync_stop();
    mac.write(page, "unsent ");
    mac.core
        .set_account_workspaces(&[(ws.to_string(), String::new(), "owner".into())])
        .unwrap();
    mac.run(Command::CreateWorkspace {
        name: "Open".into(),
        icon: String::new(),
        encrypted: false,
    });
    let open = *mac.core.workspace_id().as_uuid();
    mac.core.sync_start().unwrap();
    let mut out = mac.receive(subscribed(open, true, false)).unwrap();
    out.extend(mac.core.sync_outgoing().unwrap());
    let asked = out.iter().any(|m| {
        matches!(&m.body, Some(client_message::Body::Subscribe(s))
            if s.doc == page.as_uuid().as_bytes() && s.encrypted)
    });
    assert!(asked, "{out:?}");
    // The server says it's readable, and which version it holds: an empty one.
    let answer = mac
        .receive(Body::Subscribed(Subscribed {
            doc: page.as_uuid().as_bytes().to_vec(),
            head_seq: 1,
            writable: true,
            version: VersionVector::default().encode(),
            ..Default::default()
        }))
        .unwrap();
    assert!(
        !answer
            .iter()
            .any(|m| matches!(m.body, Some(client_message::Body::Push(_)))),
        "{answer:?}"
    );
}

#[test]
fn a_key_the_server_made_is_never_sealed_with() {
    let (mut mac, ws, _) = Device::sealed("the password is marmalade");
    let (_, mine) = crate::e2ee::newest_key(&mac.core.store, &ws).unwrap();
    let servers = SymKey::from_bytes(random());

    // In place of the one held, or for a later epoch, chained to nothing or to its own.
    let chained = |to: &SymKey| chain_seal(&servers, ws.as_bytes(), 2, to, &mut OsRandom).unwrap();
    let mut with_chain = mac.wrap(ws, 2, &servers);
    with_chain.chain = chained(&SymKey::from_bytes(random()));
    for forged in [
        mac.wrap(ws, 1, &servers),
        mac.wrap(ws, 2, &servers),
        with_chain,
    ] {
        assert!(matches!(
            mac.keys(ws, vec![forged]),
            Err(SyncError::OtherKey)
        ));
        assert_eq!(
            crate::e2ee::newest_key(&mac.core.store, &ws).unwrap(),
            (1, mine.clone())
        );
        // Nothing is sealed while the two disagree.
        let sealer = crate::e2ee::Sealer::load(&mac.core.store).unwrap().unwrap();
        assert!(!sealer.holds(&ws));
    }
    // The server says it lost the workspace, then hands out its own key for it.
    mac.core.workspace_to_join(&[]).unwrap();
    mac.core.sync_start().unwrap();
    assert!(matches!(
        mac.keys(ws, vec![mac.wrap(ws, 1, &servers)]),
        Err(SyncError::OtherKey)
    ));
    // The one held settles it.
    mac.keys(ws, vec![mac.wrap(ws, 1, &mine)]).unwrap();
    let sealer = crate::e2ee::Sealer::load(&mac.core.store).unwrap().unwrap();
    assert!(sealer.holds(&ws));
}

#[test]
fn a_device_away_for_several_rotations_takes_the_newest_key() {
    let (mut mac, ws, _) = Device::sealed("hello");
    let (_, first) = crate::e2ee::newest_key(&mac.core.store, &ws).unwrap();
    // As the server sends them: every epoch's chain, and a wrap only of the newest.
    let mut keys = Vec::new();
    let mut before = first.clone();
    for epoch in 2..=4u8 {
        let key = SymKey::from_bytes([epoch; 32]);
        let chain = chain_seal(&key, ws.as_bytes(), epoch.into(), &before, &mut OsRandom).unwrap();
        keys.push(ContainerKey {
            container: ws.as_bytes().to_vec(),
            epoch: epoch.into(),
            chain,
            ..Default::default()
        });
        before = key;
    }
    let last = mac.wrap(ws, 4, &before);
    let newest = keys.last_mut().unwrap();
    newest.wrapped = last.wrapped;
    newest.account_version = 1;
    mac.keys(ws, keys).unwrap();
    assert_eq!(
        crate::e2ee::newest_key(&mac.core.store, &ws).unwrap(),
        (4, before.clone())
    );
    // Brought back to a server that lost it, it starts again at its first epoch with the same key,
    // which another device that has it takes.
    mac.core.workspace_to_join(&[]).unwrap();
    assert_eq!(
        crate::e2ee::newest_key(&mac.core.store, &ws).unwrap(),
        (1, before)
    );
}

#[test]
fn keys_go_only_to_people_of_the_workspace_theyre_for() {
    let (mut mac, ws, _) = Device::sealed("hello");
    let own = mac.core.ensure_account_document(true).unwrap().unwrap();
    let stranger = AccountKeys::generate(&mut OsRandom).unwrap();
    let id = Uuid::now_v7();
    let to = drusite_proto::AccountKeys {
        user: id.as_bytes().to_vec(),
        version: 1,
        signing_public: stranger.signing.public().0.to_vec(),
        encryption_public: stranger.encryption.public().as_bytes().to_vec(),
        steps: Vec::new(),
        signing_history: vec![stranger.signing.public().0.to_vec()],
    };
    let work = |workspace: Uuid, container: Uuid, rotate: bool| {
        Body::KeyWork(KeyWork {
            workspace: workspace.as_bytes().to_vec(),
            container: container.as_bytes().to_vec(),
            epoch: 1,
            waiting: if rotate { vec![] } else { vec![to.clone()] },
            rotate,
            keep: if rotate { vec![to.clone()] } else { vec![] },
            tokens: Vec::new(),
        })
    };
    // This person's own document, with their chats: nobody else's, waiting or kept.
    assert_eq!(mac.receive(work(ws, own, false)).unwrap(), []);
    assert_eq!(mac.receive(work(ws, own, true)).unwrap(), []);
    // Another workspace's key, asked for here.
    mac.run(Command::CreateWorkspace {
        name: "Other".into(),
        icon: String::new(),
        encrypted: true,
    });
    let other = *mac.core.workspace_id().as_uuid();
    mac.core.sync_start().unwrap();
    assert_eq!(mac.receive(work(other, ws, false)).unwrap(), []);
    assert_eq!(mac.receive(work(ws, ws, false)).unwrap(), []);
    // The open workspace's own, for someone the server says is in it: that's what it's for.
    assert_eq!(mac.receive(work(other, other, false)).unwrap().len(), 1);
}

#[test]
fn a_standard_workspace_naming_a_sealed_page_doesnt_get_it() {
    let (mut mac, _, secret) = Device::sealed("the password is marmalade");
    mac.run(Command::CreateWorkspace {
        name: "Standard".into(),
        icon: String::new(),
        encrypted: false,
    });
    let ws = *mac.core.workspace_id().as_uuid();
    mac.core.sync_start().unwrap();
    mac.receive(subscribed(ws, true, false)).unwrap();

    // The server writes the sealed page's ID into this workspace's tree.
    let theirs = mac.core.workspace.export_snapshot().unwrap();
    let mut theirs = drusite_crdt::Workspace::load(&theirs).unwrap();
    let before = theirs.version();
    theirs
        .place_page(
            &Page::create_same(secret, &[]).unwrap(),
            None,
            "Nothing",
            drusite_model::PageKind::Page,
            &[],
        )
        .unwrap();
    let mut out = mac
        .receive(Body::Updates(Updates {
            doc: ws.as_bytes().to_vec(),
            entries: vec![Entry {
                seq: 2,
                data: theirs.export_updates(&before).unwrap(),
                snapshot: false,
            }],
            ..Default::default()
        }))
        .unwrap();
    assert!(mac.core.workspace.has_page(secret));
    // Then says it lost it.
    out.extend(
        mac.receive(subscribed(*secret.as_uuid(), false, false))
            .unwrap(),
    );
    out.extend(mac.core.sync_outgoing().unwrap());
    assert!(
        !out.iter().any(|m| match &m.body {
            Some(client_message::Body::Subscribe(s)) => s.doc == secret.as_uuid().as_bytes(),
            Some(client_message::Body::Push(p)) => p.doc == secret.as_uuid().as_bytes(),
            _ => false,
        }),
        "{out:?}"
    );
    assert!(mac.core.page_snapshot(secret).unwrap().is_none());
}

#[test]
fn an_update_that_cant_be_applied_doesnt_stop_the_rest() {
    let mut mac = Device::new();
    let ws = *mac.core.workspace_id().as_uuid();
    let page = mac.page("Plans", "hello");
    let doc = *page.as_uuid();
    mac.core.sync_start().unwrap();
    mac.receive(subscribed(ws, true, false)).unwrap();
    mac.receive(subscribed(doc, true, false)).unwrap();

    let snapshot = mac.core.page_snapshot(page).unwrap().unwrap().0;
    let mut good = Page::load(&snapshot).unwrap();
    let before = good.version();
    let block = good.order()[0];
    good.insert_text(block, 0, "good ").unwrap();
    // Another document's whole history, creation and all.
    let foreign = Page::create()
        .unwrap()
        .export_updates(&VersionVector::default());
    let entry = |seq, data| Entry {
        seq,
        data,
        snapshot: false,
    };
    // Open in the app, which goes on with the same page.
    mac.run(Command::OpenPage { page });
    for (doc, more) in [
        (doc, vec![entry(3, good.export_updates(&before).unwrap())]),
        (ws, vec![]),
    ] {
        let mut entries = vec![entry(2, foreign.as_ref().unwrap().clone())];
        entries.extend(more);
        mac.receive(Body::Updates(Updates {
            doc: doc.as_bytes().to_vec(),
            entries,
            ..Default::default()
        }))
        .unwrap();
    }
    assert_eq!(mac.text(page), "good hello");
    assert_eq!(mac.core.quarantined(), 2);
    // Past it: not asked for again.
    let seq = |c: &Core, d: Uuid| c.store.sync_state(&d.to_string()).unwrap().server_seq;
    assert_eq!((seq(&mac.core, doc), seq(&mac.core, ws)), (3, 2));
    mac.write(page, "still ");
    assert!(mac.text(page).starts_with("still "));
    mac.page("Another", "works");
    assert!(!mac.core.sync_outgoing().unwrap().is_empty());
}

/// A private page stays under its own tree's key when someone lists it in the workspace too. Taken out
/// of the tree, by someone who has it, it's the workspace's.
#[test]
fn a_private_page_isnt_sealed_for_the_workspace_because_its_listed_there() {
    let (mut mac, ws, page) = Device::sealed("the password is marmalade");
    let doc = *page.as_uuid();
    let mut seq = 1;
    // An entry of one of this person's devices, sealed with the keys held here.
    let mut deliver = |mac: &mut Device, doc: Uuid, kind: WireKind, data: Vec<u8>| {
        seq += 1;
        let sealer = crate::e2ee::Sealer::load(&mac.core.store).unwrap().unwrap();
        let data = sealer.seal(&ws, &doc, &doc, kind, &data, None).unwrap();
        let certificate = bytes(&mac.account["devices"][0]["certificate"]);
        mac.receive(Body::Updates(Updates {
            doc: doc.as_bytes().to_vec(),
            encrypted: true,
            entries: vec![Entry {
                seq,
                data,
                snapshot: false,
            }],
            certificates: vec![drusite_proto::DeviceCertificate {
                device: DEVICE.as_bytes().to_vec(),
                user: USER.as_bytes().to_vec(),
                account_version: 1,
                certificate,
                scope: Vec::new(),
            }],
            ..Default::default()
        }))
        .unwrap();
    };
    // Moved to Private on another device.
    let mut other =
        drusite_crdt::Workspace::load(&mac.core.workspace.export_snapshot().unwrap()).unwrap();
    let before = other.version();
    let tree = other.create_tree().unwrap();
    other.move_to_tree(page, Some(tree)).unwrap();
    crate::e2ee::new_container_key(&mut mac.core.store, tree.as_uuid()).unwrap();
    mac.core
        .set_trees(
            &[crate::trees::TreeAccess {
                id: tree,
                role: "editor".into(),
                private: true,
                everyone: false,
            }],
            None,
        )
        .unwrap();
    let update = other.export_updates(&before).unwrap();
    deliver(&mut mac, ws, WireKind::Workspace, update);
    let snapshot = other.tree_export_snapshot(tree).unwrap();
    deliver(&mut mac, *tree.as_uuid(), WireKind::Tree, snapshot);
    assert_eq!(mac.core.container_of(doc), *tree.as_uuid());

    // An editor of the workspace lists the page there.
    let mut theirs =
        drusite_crdt::Workspace::load(&mac.core.workspace.export_snapshot().unwrap()).unwrap();
    let before = theirs.version();
    theirs
        .place_page(
            &Page::create_same(page, &[]).unwrap(),
            None,
            "Mine now",
            drusite_model::PageKind::Page,
            &[],
        )
        .unwrap();
    let update = theirs.export_updates(&before).unwrap();
    deliver(&mut mac, ws, WireKind::Workspace, update);
    assert_eq!(mac.core.workspace.tree_of(page), Some(tree));
    assert_eq!(mac.core.container_of(doc), *tree.as_uuid());
    mac.write(page, "private ");
    let sealed: Vec<Uuid> = mac
        .core
        .sync_outgoing()
        .unwrap()
        .iter()
        .filter_map(|m| match &m.body {
            Some(client_message::Body::Push(p)) if p.doc == doc.as_bytes() => {
                let entry = drusite_e2ee::entry::ParsedEntry::parse(&p.update).unwrap();
                Some(Uuid::from_bytes(entry.header.container))
            }
            _ => None,
        })
        .collect();
    assert_eq!(sealed, [*tree.as_uuid()]);

    // Moved back to the workspace by someone who has it.
    let before = (other.version(), other.tree_version(tree).unwrap());
    other.move_to_tree(page, None).unwrap();
    let update = other.export_updates(&before.0).unwrap();
    deliver(&mut mac, ws, WireKind::Workspace, update);
    let update = other.tree_export_updates(tree, &before.1).unwrap();
    deliver(&mut mac, *tree.as_uuid(), WireKind::Tree, update);
    assert_eq!(mac.core.container_of(doc), ws);
}

/// The same as [`an_update_that_cant_be_applied_doesnt_stop_the_rest`], for a private or shared tree.
#[test]
fn an_update_a_tree_cant_take_doesnt_stop_it() {
    let mut mac = Device::new();
    let ws = *mac.core.workspace_id().as_uuid();
    let page = mac.page("Plans", "hello");
    mac.core.sync_start().unwrap();
    mac.receive(subscribed(ws, true, false)).unwrap();
    let mut other =
        drusite_crdt::Workspace::load(&mac.core.workspace.export_snapshot().unwrap()).unwrap();
    let tree = other.create_tree().unwrap();
    other.move_to_tree(page, Some(tree)).unwrap();
    mac.core
        .set_trees(
            &[crate::trees::TreeAccess {
                id: tree,
                role: "editor".into(),
                private: false,
                everyone: false,
            }],
            None,
        )
        .unwrap();
    let entry = |seq, data| Entry {
        seq,
        data,
        snapshot: false,
    };
    let send = |mac: &mut Device, entries| {
        mac.receive(Body::Updates(Updates {
            doc: tree.as_uuid().as_bytes().to_vec(),
            entries,
            ..Default::default()
        }))
        .unwrap();
    };
    let snapshot = other.tree_export_snapshot(tree).unwrap();
    let before = other.tree_version(tree).unwrap();
    other.set_title(page, "Renamed").unwrap();
    let good = other.tree_export_updates(tree, &before).unwrap();
    // Another workspace's beginning, which would say whose tree this is.
    let foreign = drusite_crdt::Workspace::create()
        .unwrap()
        .export_updates(&VersionVector::default())
        .unwrap();
    send(&mut mac, vec![entry(1, snapshot)]);
    send(&mut mac, vec![entry(2, foreign), entry(3, good)]);
    assert_eq!(mac.core.quarantined(), 1);
    let state = mac.core.store.sync_state(&tree.to_string()).unwrap();
    assert_eq!(state.server_seq, 3);
    // As it's kept, too.
    let mut kept = drusite_crdt::Workspace::load(&other.export_snapshot().unwrap()).unwrap();
    mac.core
        .store
        .load_tree_into(&mut kept, &tree.to_string())
        .unwrap()
        .unwrap();
    assert_eq!(kept.title(page).unwrap(), "Renamed");
    assert_eq!(kept.tree_ids(), [tree]);
}

#[test]
fn replacing_the_keys_gives_the_new_root_key_to_this_persons_devices_and_recovery_key_only() {
    let mut mac = Device::new();
    let mine = (DEVICE, mac.account["devices"][0]["certificate"].clone());
    let recovery = mac.account["recoveryPublic"].clone();
    let rotate = |mac: &mut Device, recovery: &Value, devices: &[(Uuid, Value)], remove: Uuid| {
        let keys = mac.record(recovery, devices);
        mac.core.handle(Command::E2eeRotate {
            keys,
            remove: vec![remove.to_string()],
        })
    };
    let listed = |r: Result<Response, _>| -> Vec<String> {
        let Ok(Response::E2eeBody { body }) = r else {
            panic!("{r:?}")
        };
        serde_json::from_str::<Value>(&body).unwrap()["devices"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["device"].as_str().unwrap().to_owned())
            .collect()
    };
    // An agent token's certificate, listed as a device.
    let Response::Workspaces { workspaces } = mac.run(Command::CreateWorkspace {
        name: "Secrets".into(),
        icon: String::new(),
        encrypted: true,
    }) else {
        panic!()
    };
    let ws = workspaces.iter().find(|w| w.current).unwrap().id;
    let Response::AgentTokenMade { body, .. } = mac.run(Command::MakeAgentToken {
        workspaces: vec![ws.to_string()],
    }) else {
        panic!()
    };
    let token: Value = serde_json::from_str(&body).unwrap();
    let agent = (
        token["id"].as_str().unwrap().parse().unwrap(),
        token["certificate"].clone(),
    );
    let gone = Uuid::now_v7();
    let made = rotate(&mut mac, &recovery, &[mine.clone(), agent], gone);
    assert_eq!(listed(made), [DEVICE.to_string()]);

    // The device being removed, listed under another ID: its certificate says who it is.
    let elsewhere = (Uuid::now_v7(), mine.1.clone());
    assert_eq!(
        listed(rotate(
            &mut mac,
            &recovery,
            std::slice::from_ref(&elsewhere),
            DEVICE
        )),
        Vec::<String>::new()
    );
    assert!(rotate(&mut mac, &recovery, &[elsewhere], gone).is_err());

    // The server's own recovery key in place of this person's.
    let servers = AccountKeys::generate(&mut OsRandom).unwrap();
    let forged = json!(B64.encode(servers.encryption.public().as_bytes()));
    let refused = rotate(&mut mac, &forged, std::slice::from_ref(&mine), gone);
    assert!(refused.unwrap_err().message.contains("recovery key"));
    // Made anew here, it's the one from then on.
    let Response::E2eeSetUp { body, .. } = mac.run(Command::E2eeNewRecoveryKey) else {
        panic!()
    };
    let body: Value = serde_json::from_str(&body).unwrap();
    assert!(rotate(&mut mac, &recovery, std::slice::from_ref(&mine), gone).is_err());
    assert_eq!(
        listed(rotate(&mut mac, &body["recoveryPublic"], &[mine], gone)),
        [DEVICE.to_string()]
    );
}

#[test]
fn approving_gives_the_keys_only_to_the_device_whose_code_was_compared() {
    use drusite_e2ee::sas::{Side, commit};
    let request = |id: Uuid, nonce: &[u8; 32]| {
        let k = AccountKeys::generate(&mut OsRandom).unwrap();
        let side = Side {
            signing: &k.signing.public(),
            encryption: k.encryption.public(),
        };
        json!({
            "id": "r1", "device": id,
            "signingPublic": B64.encode(k.signing.public().0),
            "encryptionPublic": B64.encode(k.encryption.public().as_bytes()),
            "commitment": B64.encode(commit(side, nonce)),
        })
    };
    let mut mac = Device::new();
    let phone = Uuid::now_v7();
    let (phones, others) = (random(), random());
    let (real, servers) = (request(phone, &phones), request(phone, &others));
    let with = |r: &Value, approver: &Value, nonce: &[u8; 32]| {
        let mut r = r.clone();
        r["approverNonce"] = approver.clone();
        r["newNonce"] = json!(B64.encode(nonce));
        r.to_string()
    };
    let answer = |mac: &mut Device| {
        let Response::E2eeBody { body } = mac.run(Command::E2eeAnswer {
            approval: real.to_string(),
        }) else {
            panic!()
        };
        serde_json::from_str::<Value>(&body).unwrap()["nonce"].clone()
    };
    let nonce = answer(&mut mac);
    let honest = with(&real, &nonce, &phones);
    let swapped = with(&servers, &nonce, &others);

    // Other keys since it answered, with a commitment of their own that checks out: no code.
    let code = |mac: &mut Device, approval: &str| {
        mac.core.handle(Command::E2eeApproverCode {
            approval: approval.to_owned(),
        })
    };
    let approve = |mac: &mut Device, approval: &str| {
        mac.core.handle(Command::E2eeApprove {
            approval: approval.to_owned(),
        })
    };
    assert!(code(&mut mac, &swapped).is_err());
    // Nor before a code was shown, nor swapped in after.
    assert!(approve(&mut mac, &honest).is_err());
    assert!(code(&mut mac, &honest).is_ok());
    assert!(approve(&mut mac, &swapped).is_err());
    assert!(approve(&mut mac, &honest).is_ok());
    // Taken up again, it's compared again.
    let nonce = answer(&mut mac);
    assert!(approve(&mut mac, &with(&real, &nonce, &phones)).is_err());
}

/// A device asking for the keys, and the exchange as its server passes it on.
struct Asking {
    phone: Core,
    id: Uuid,
    /// The server's record of the request, with what each side sent so far.
    approval: Value,
    _dir: tempfile::TempDir,
}

impl Asking {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut phone =
            Core::open(dir.path(), &StoreKey::generate().unwrap(), Box::new(|_| {})).unwrap();
        let id = Uuid::now_v7();
        let Response::E2eeBody { body } = phone.handle(Command::E2eeRequestApproval).unwrap()
        else {
            panic!()
        };
        let mut approval: Value = serde_json::from_str(&body).unwrap();
        approval["id"] = json!("r1");
        approval["device"] = json!(id);
        Self {
            phone,
            id,
            approval,
            _dir: dir,
        }
    }

    /// The code it shows for an approver with this certificate (of `account`) and nonce.
    fn code(
        &mut self,
        account: &Value,
        certificate: &Value,
        nonce: &Value,
    ) -> Result<String, crate::api::ApiError> {
        self.approval["approverCertificate"] = certificate.clone();
        self.approval["approverNonce"] = nonce.clone();
        match self.phone.handle(Command::E2eeReveal {
            approval: self.approval.to_string(),
            account_signing: account["signingPublic"].as_str().unwrap().to_owned(),
        })? {
            Response::E2eeCode { code, body } => {
                let body: Value = serde_json::from_str(&body.unwrap()).unwrap();
                self.approval["newNonce"] = body["nonce"].clone();
                Ok(code)
            }
            other => panic!("{other:?}"),
        }
    }

    /// Takes up the request on `mac`: what the server passes to the phone.
    fn answered(&mut self, mac: &mut Device) -> Result<String, crate::api::ApiError> {
        let Response::E2eeBody { body } = mac.run(Command::E2eeAnswer {
            approval: self.approval.to_string(),
        }) else {
            panic!()
        };
        let nonce = serde_json::from_str::<Value>(&body).unwrap()["nonce"].clone();
        let account = mac.account.clone();
        self.code(&account, &account["devices"][0]["certificate"], &nonce)
    }

    /// The person compared the codes on `mac`, and approved.
    fn approved(&self, mac: &mut Device) -> (String, Value) {
        let approval = self.approval.to_string();
        let Response::E2eeCode { code, .. } = mac.run(Command::E2eeApproverCode {
            approval: approval.clone(),
        }) else {
            panic!()
        };
        let Response::E2eeBody { body } = mac.run(Command::E2eeApprove { approval }) else {
            panic!()
        };
        (code, serde_json::from_str(&body).unwrap())
    }

    fn confirm(&mut self, code: &str) -> bool {
        let code = code.to_owned();
        self.phone.handle(Command::E2eeConfirmCode { code }).is_ok()
    }

    /// What it makes of the server's record of the account, given `yes` as the approval.
    fn adopt(&mut self, account: &Value, version: u32, changes: &Value, yes: &Value) -> E2eeStatus {
        let keys = json!({
            "user": USER, "thisDevice": self.id,
            "keys": {
                "version": version,
                "signingPublic": account["signingPublic"],
                "encryptionPublic": account["encryptionPublic"],
                "sealedPrivate": account["sealedPrivate"],
                "recoveryPublic": account["recoveryPublic"],
                "rootWrappedRecovery": account["rootWrappedRecovery"],
                "keyChanges": changes,
                "device": yes,
            }
        })
        .to_string();
        match self.phone.handle(Command::E2eeSync { keys }).unwrap() {
            Response::E2ee { status, .. } => status,
            other => panic!("{other:?}"),
        }
    }

    fn holds_nothing(&mut self) -> bool {
        matches!(
            self.phone.handle(Command::E2eeLocal).unwrap(),
            Response::E2ee {
                status: E2eeStatus::Unknown | E2eeStatus::Waiting,
                ..
            }
        )
    }
}

#[test]
fn a_new_device_takes_only_the_account_its_approver_signed_for() {
    // As it should go. Until the person says the codes are the same, nothing is taken.
    let mut mac = Device::new();
    let mut asking = Asking::new();
    let code = asking.answered(&mut mac).unwrap();
    let (macs, yes) = asking.approved(&mut mac);
    assert_eq!(code, macs);
    let account = mac.account.clone();
    let none = json!([]);
    assert_eq!(asking.adopt(&account, 1, &none, &yes), E2eeStatus::Waiting);
    assert!(!asking.confirm(if code == "000000" { "000001" } else { "000000" }));
    assert!(asking.holds_nothing());
    assert!(asking.confirm(&code));
    assert_eq!(
        asking.adopt(&account, 1, &none, &yes),
        E2eeStatus::Ready { version: 1 }
    );

    // An account of the server's own, once the codes were compared: wrapped to the new device and
    // certified as an approval is, with what the real approver signed, with nothing, or signed by a
    // device of that account.
    let mut servers = Device::new();
    for attempt in 0..3 {
        let mut asking = Asking::new();
        let code = asking.answered(&mut mac).unwrap();
        let (_, yes) = asking.approved(&mut mac);
        assert!(asking.confirm(&code));
        // The server plays the new device to its own account's device, to get what it would sign.
        let mut forged = {
            let Response::E2eeBody { body } = servers.run(Command::E2eeAnswer {
                approval: asking.approval.to_string(),
            }) else {
                panic!()
            };
            let nonce = serde_json::from_str::<Value>(&body).unwrap()["nonce"].clone();
            asking.approval["approverNonce"] = nonce;
            asking.approved(&mut servers).1
        };
        match attempt {
            0 => forged["statement"] = yes["statement"].clone(),
            1 => forged["statement"] = Value::Null,
            _ => {}
        }
        let theirs = servers.account.clone();
        assert_eq!(
            asking.adopt(&theirs, 1, &none, &forged),
            E2eeStatus::Unproven
        );
        assert!(asking.holds_nothing());
        // It asks again rather than waiting on.
        assert_ne!(asking.adopt(&account, 1, &none, &yes), E2eeStatus::Waiting);
        assert!(asking.holds_nothing());
    }
}

#[test]
fn what_an_approver_signed_counts_for_that_exchange_only() {
    let mut mac = Device::new();
    let mut asking = Asking::new();
    asking.answered(&mut mac).unwrap();
    let (_, before) = asking.approved(&mut mac);
    // The same device asks again, with new keys.
    let Response::E2eeBody { body } = asking.phone.handle(Command::E2eeRequestApproval).unwrap()
    else {
        panic!()
    };
    asking.approval = serde_json::from_str(&body).unwrap();
    asking.approval["id"] = json!("r2");
    asking.approval["device"] = json!(asking.id);
    let code = asking.answered(&mut mac).unwrap();
    let (_, mut yes) = asking.approved(&mut mac);
    assert!(asking.confirm(&code));
    yes["statement"] = before["statement"].clone();
    let account = mac.account.clone();
    assert_eq!(
        asking.adopt(&account, 1, &json!([]), &yes),
        E2eeStatus::Unproven
    );
}

#[test]
fn a_rejected_code_gives_the_new_device_nothing_whatever_the_server_says() {
    // The server stands between the two: the new device sees an approver of the server's, whose
    // code is another. The person rejects it there; the server tells the new device it's approved.
    let mut servers = Device::new();
    let mut asking = Asking::new();
    asking.answered(&mut servers).unwrap();
    let (_, yes) = asking.approved(&mut servers);
    let theirs = servers.account.clone();
    assert_eq!(
        asking.adopt(&theirs, 1, &json!([]), &yes),
        E2eeStatus::Waiting
    );
    assert!(asking.holds_nothing());
}

#[test]
fn a_new_device_shows_its_code_to_one_approver_only() {
    let mut mac = Device::new();
    let mut other = Device::new();
    let mut asking = Asking::new();
    let code = asking.answered(&mut mac).unwrap();
    // The same again (it restarted): the same code.
    let (account, seen) = (mac.account.clone(), asking.approval.clone());
    let again = asking.code(
        &account,
        &seen["approverCertificate"],
        &seen["approverNonce"],
    );
    assert_eq!(again.unwrap(), code);
    // Its nonce is out: another nonce or device could be chosen for its code.
    let nonce = json!(B64.encode(random::<32>()));
    let refused = asking.code(&account, &seen["approverCertificate"], &nonce);
    assert_eq!(
        refused.unwrap_err().code,
        crate::api::ErrorCode::OtherApprover
    );
    assert!(asking.answered(&mut other).is_err());
}

#[test]
fn keys_replaced_before_a_new_device_took_them_follow_by_signed_steps() {
    let next = AccountKeys::generate(&mut OsRandom).unwrap();
    let root = SymKey::generate(&mut OsRandom).unwrap();
    for honest in [true, false] {
        let mut mac = Device::new();
        let mut asking = Asking::new();
        let code = asking.answered(&mut mac).unwrap();
        let (_, yes) = asking.approved(&mut mac);
        assert!(asking.confirm(&code));
        // Version 2, given to the new device as it's listed by then.
        let signer = if honest {
            crate::e2ee::account_signing(&mac.core.store)
        } else {
            SigningKeyPair::generate(&mut OsRandom).unwrap()
        };
        let public = |v: &Value| EncryptionPublic::from_bytes(&bytes(v)).unwrap();
        let encryption = public(&asking.approval["encryptionPublic"]);
        let mut context = USER.as_bytes().to_vec();
        context.extend(2u32.to_be_bytes());
        context.extend(asking.id.as_bytes());
        let certificate = drusite_e2ee::identity::DeviceCertificate {
            user: *USER.as_bytes(),
            account_version: 2,
            device: *asking.id.as_bytes(),
            signing: drusite_e2ee::identity::SigningPublic(
                bytes(&asking.approval["signingPublic"]).try_into().unwrap(),
            ),
            encryption: encryption.clone(),
            created_ms: 1,
            agent: false,
        }
        .issue(&next.signing)
        .unwrap();
        let wrapped = wrap_key(
            &encryption,
            WrapPurpose::RootToDevice,
            &context,
            &root,
            &mut OsRandom,
        )
        .unwrap();
        let sealed = next.seal(&root, USER.as_bytes(), 2, &mut OsRandom).unwrap();
        let account = json!({
            "signingPublic": B64.encode(next.signing.public().0),
            "encryptionPublic": B64.encode(next.encryption.public().as_bytes()),
            "sealedPrivate": B64.encode(sealed),
            "recoveryPublic": mac.account["recoveryPublic"],
            "rootWrappedRecovery": mac.account["rootWrappedRecovery"],
        });
        let step = KeyChange::sign(next.public(*USER.as_bytes(), 2), &signer).unwrap();
        let changes = json!([
            { "version": 1, "keyChange": null },
            { "version": 2, "keyChange": B64.encode(step) },
        ]);
        let given = json!({
            "certificate": B64.encode(certificate), "rootWrapped": B64.encode(wrapped),
            "statement": yes["statement"],
        });
        let keys = json!({
            "user": USER, "thisDevice": asking.id,
            "keys": {
                "version": 2, "signingPublic": account["signingPublic"],
                "encryptionPublic": account["encryptionPublic"],
                "sealedPrivate": account["sealedPrivate"],
                "recoveryPublic": account["recoveryPublic"],
                "rootWrappedRecovery": account["rootWrappedRecovery"],
                "keyChanges": changes, "device": given,
            }
        });
        let synced = asking.phone.handle(Command::E2eeSync {
            keys: keys.to_string(),
        });
        if honest {
            let Ok(Response::E2ee { status, .. }) = synced else {
                panic!("{synced:?}")
            };
            assert_eq!(status, E2eeStatus::Ready { version: 2 });
        } else {
            assert!(synced.is_err(), "{synced:?}");
            assert!(asking.holds_nothing());
        }
    }
}

#[test]
fn an_agent_token_gets_only_the_keys_of_workspaces_it_was_made_for() {
    let mut mac = Device::new();
    let mut made = |name: &str| {
        mac.run(Command::CreateWorkspace {
            name: name.into(),
            icon: String::new(),
            encrypted: true,
        });
        *mac.core.workspace_id().as_uuid()
    };
    let (chosen, other) = (made("Chosen"), made("Other"));
    let Response::AgentTokenMade { body, .. } = mac.run(Command::MakeAgentToken {
        workspaces: vec![chosen.to_string()],
    }) else {
        panic!()
    };
    let token: Value = serde_json::from_str(&body).unwrap();
    let id: Uuid = token["id"].as_str().unwrap().parse().unwrap();
    // The server offers it as one of a workspace's tokens, with whatever scope it likes.
    let given = |mac: &mut Device, ws: Uuid, scope: Vec<u8>, rotate: bool| {
        mac.run(Command::SwitchWorkspace {
            workspace: drusite_model::WorkspaceId::from_uuid(ws),
        });
        mac.core.sync_start().unwrap();
        let sent = mac
            .receive(Body::KeyWork(KeyWork {
                workspace: ws.as_bytes().to_vec(),
                container: ws.as_bytes().to_vec(),
                epoch: 1,
                waiting: Vec::new(),
                rotate,
                keep: Vec::new(),
                tokens: vec![drusite_proto::DeviceCertificate {
                    device: id.as_bytes().to_vec(),
                    user: USER.as_bytes().to_vec(),
                    account_version: 1,
                    certificate: bytes(&token["certificate"]),
                    scope,
                }],
            }))
            .unwrap();
        sent.iter()
            .map(|m| match &m.body {
                Some(client_message::Body::ShareKeys(s)) => s.token_keys.len(),
                Some(client_message::Body::Rotate(r)) => r.token_keys.len(),
                _ => 0,
            })
            .sum::<usize>()
    };
    let scope = bytes(&token["scope"]);
    for rotate in [false, true] {
        assert_eq!(given(&mut mac, chosen, scope.clone(), rotate), 1);
        assert_eq!(given(&mut mac, other, scope.clone(), rotate), 0);
        // Without the person's word, or with another's.
        assert_eq!(given(&mut mac, chosen, Vec::new(), rotate), 0);
        let forged = drusite_e2ee::token::Scope {
            user: *USER.as_bytes(),
            account_version: 1,
            token: *id.as_bytes(),
            workspaces: vec![*chosen.as_bytes(), *other.as_bytes()],
        }
        .sign(&SigningKeyPair::generate(&mut OsRandom).unwrap())
        .unwrap();
        assert_eq!(given(&mut mac, other, forged, rotate), 0);
    }
    // Another token's scope isn't its own.
    let Response::AgentTokenMade { body, .. } = mac.run(Command::MakeAgentToken {
        workspaces: vec![chosen.to_string(), other.to_string()],
    }) else {
        panic!()
    };
    let wider: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(given(&mut mac, other, bytes(&wider["scope"]), false), 0);
}

#[test]
fn a_safety_code_covers_every_key_trusted() {
    let alex = Uuid::now_v7();
    let v1 = AccountKeys::generate(&mut OsRandom).unwrap();
    let v2 = AccountKeys::generate(&mut OsRandom).unwrap();
    let other = AccountKeys::generate(&mut OsRandom).unwrap();
    let step = |from: &SigningKeyPair, to: &AccountKeys, v: u32| {
        KeyChange::sign(to.public(*alex.as_bytes(), v), from).unwrap()
    };
    let offer =
        |first: &AccountKeys, step: Vec<u8>, encryption: &AccountKeys| drusite_proto::AccountKeys {
            user: alex.as_bytes().to_vec(),
            version: 2,
            signing_public: v2.signing.public().0.to_vec(),
            encryption_public: encryption.encryption.public().as_bytes().to_vec(),
            steps: vec![step],
            signing_history: vec![
                first.signing.public().0.to_vec(),
                v2.signing.public().0.to_vec(),
            ],
        };
    // Each is what a new device is told of Alex; the first is the truth.
    let code = |keys: drusite_proto::AccountKeys| {
        let (mut mac, ws, _) = Device::sealed("hello");
        mac.receive(Body::Updates(Updates {
            doc: ws.as_bytes().to_vec(),
            encrypted: true,
            accounts: vec![keys],
            ..Default::default()
        }))
        .unwrap();
        let Response::E2eePeople { people } = mac.run(Command::E2eePeople) else {
            panic!()
        };
        people[0].safety_code.clone()
    };
    let real = code(offer(&v1, step(&v1.signing, &v2, 2), &v2));
    assert_eq!(
        real,
        drusite_e2ee::identity::safety_code_v2(
            &v2.public(*alex.as_bytes(), 2),
            &[(1, v1.signing.public())]
        )
    );
    // Alex's signing key with the server's encryption key, or with an earlier key of the server's,
    // signed into the real one or not.
    assert_ne!(real, code(offer(&v1, step(&v1.signing, &v2, 2), &other)));
    assert_ne!(real, code(offer(&other, step(&other.signing, &v2, 2), &v2)));
    assert_ne!(real, code(offer(&other, Vec::new(), &v2)));
}

#[test]
fn a_mark_from_the_old_code_doesnt_count_and_a_signed_change_keeps_a_new_one() {
    let (mut mac, ws, _) = Device::sealed("hello");
    let alex = Uuid::now_v7();
    let v1 = AccountKeys::generate(&mut OsRandom).unwrap();
    let v2 = AccountKeys::generate(&mut OsRandom).unwrap();
    let tell = |mac: &mut Device, versions: &[&AccountKeys], steps: Vec<Vec<u8>>| {
        let last = versions.last().unwrap();
        mac.receive(Body::Updates(Updates {
            doc: ws.as_bytes().to_vec(),
            encrypted: true,
            accounts: vec![drusite_proto::AccountKeys {
                user: alex.as_bytes().to_vec(),
                version: u32::try_from(versions.len()).unwrap(),
                signing_public: last.signing.public().0.to_vec(),
                encryption_public: last.encryption.public().as_bytes().to_vec(),
                steps,
                signing_history: versions
                    .iter()
                    .map(|k| k.signing.public().0.to_vec())
                    .collect(),
            }],
            ..Default::default()
        }))
        .unwrap();
    };
    let person = |mac: &mut Device| {
        let Response::E2eePeople { people } = mac.run(Command::E2eePeople) else {
            panic!()
        };
        people[0].clone()
    };
    tell(&mut mac, &[&v1], vec![]);
    crate::e2ee::verified_before_0_14(&mut mac.core.store, &alex.to_string());
    let p = person(&mut mac);
    assert!(!p.verified && !p.changed);
    mac.run(Command::E2eeTrust {
        user: alex.to_string(),
        verified: true,
        code: p.safety_code.clone(),
    });
    assert!(person(&mut mac).verified);
    let step = KeyChange::sign(v2.public(*alex.as_bytes(), 2), &v1.signing).unwrap();
    tell(&mut mac, &[&v1, &v2], vec![step]);
    let after = person(&mut mac);
    assert!(after.verified && after.safety_code != p.safety_code);
    // The code shown before isn't theirs any more.
    let late = mac.core.handle(Command::E2eeTrust {
        user: alex.to_string(),
        verified: true,
        code: p.safety_code,
    });
    assert!(late.is_err());
}

/// What an app before 0.14 kept, it kept on the server's word.
#[test]
fn a_store_from_before_goes_by_its_own_facts() {
    let (mut mac, ws, page) = Device::sealed("the password is marmalade");
    crate::e2ee::as_before_0_14(&mut mac.core.store, &ws, page.as_uuid());
    assert!(
        !mac.core
            .converting_to()
            .is_some_and(|to| to == "decrypting")
    );
    let out = mac.core.sync_start().unwrap();
    assert_eq!(readable(&out), 0);
    assert!(out.iter().all(|m| match &m.body {
        Some(client_message::Body::Subscribe(s)) => s.encrypted,
        _ => true,
    }));
}

/// Encryption was turned off before 0.14, which left nothing to show it: a device that still has the
/// workspace as encrypted doesn't sync it. Removed from the device, it opens as the server has it.
#[test]
fn a_workspace_turned_off_before_proofs_opens_again_once_removed() {
    let (mut mac, ws, page) = Device::sealed("the plans");
    crate::e2ee::as_before_0_14(&mut mac.core.store, &ws, page.as_uuid());
    let id = mac.core.workspace_id();
    mac.core.workspace_listed(id, false).unwrap();
    mac.core.sync_start().unwrap();
    assert_eq!(
        mac.receive(standard(ws)).unwrap_err().to_string(),
        super::NOT_TURNED_OFF
    );

    mac.run(Command::CreateWorkspace {
        name: "Other".into(),
        icon: String::new(),
        encrypted: false,
    });
    mac.core.workspace_listed(id, false).unwrap();
    let marked = |mac: &Device| crate::e2ee::is_encrypted(&mac.core.store, &ws).unwrap();
    assert!(marked(&mac), "only its being elsewhere changes nothing");
    mac.run(Command::RemoveWorkspace {
        workspace: id,
        force: true,
    });
    mac.core.workspace_listed(id, false).unwrap();
    assert!(!marked(&mac));
}

/// Encryption was turned off and on again while this device was away: a new key, which the proof
/// lets it take.
#[test]
fn a_device_away_while_encryption_was_off_takes_the_new_key() {
    let (mut mac, ws, _) = Device::sealed("hello");
    let (_, old) = crate::e2ee::newest_key(&mac.core.store, &ws).unwrap();
    let new = SymKey::from_bytes(random());
    let wrapped = mac.wrap(ws, 1, &new);
    assert!(mac.keys(ws, vec![wrapped.clone()]).is_err());
    mac.receive(Body::TurnedOff(TurnedOff {
        proofs: vec![drusite_e2ee::proof::prove(
            ws.as_bytes(),
            &random(),
            &[(1, old)],
        )],
    }))
    .unwrap();
    mac.keys(ws, vec![wrapped]).unwrap();
    assert_eq!(
        crate::e2ee::newest_key(&mac.core.store, &ws).unwrap(),
        (1, new)
    );
}
