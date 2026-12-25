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
use crate::api::{Command, Edit, Response};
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
    assert_eq!(mac.core.conversion_batch(20).unwrap(), None);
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
