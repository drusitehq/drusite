// SPDX-License-Identifier: AGPL-3.0-or-later

//! Golden test vectors: every format, made from a deterministic source, compared byte for byte
//! with `vectors/v1.txt`. The same test runs natively and as wasm, which is how every platform
//! is shown to agree. Then the stored bytes are opened, so what 1.0 wrote stays readable.
//!
//! To change a format on purpose, bump its format or suite byte, never the old vectors. While a
//! format is still being written (before 0.1.0), `UPDATE_VECTORS=1 cargo test -p drusite-e2ee
//! --test vectors` rewrites the file.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;

use drusite_e2ee::entry::{EntryHeader, EntryKind, ParsedEntry, open_detached_version, seal_entry};
use drusite_e2ee::file::{file_id, open_file, seal_file};
use drusite_e2ee::identity::{
    AccountKeys, DeviceCertificate, KeyChange, SigningKeyPair, open_earlier, safety_code_v2,
    seal_earlier,
};
use drusite_e2ee::key::document_key;
use drusite_e2ee::proof::{check, proof_key, prove};
use drusite_e2ee::recovery::RecoveryKey;
use drusite_e2ee::rng::Deterministic;
use drusite_e2ee::sas::{self, Side};
use drusite_e2ee::token::{
    Scope, TokenKeys, open_effects, open_summary, seal_effects, seal_summary,
};
use drusite_e2ee::wrap::{
    WrapPurpose, chain_open, chain_seal, container_context, unwrap_key, wrap_key,
};
use drusite_e2ee::{SymKey, pad};

const STORED: &str = include_str!("../vectors/v1.txt");

const USER: [u8; 16] = [0x11; 16];
const WORKSPACE: [u8; 16] = [0x22; 16];
const DOC: [u8; 16] = [0x33; 16];
const DEVICE: [u8; 16] = [0x44; 16];

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

/// Big values are stored as their BLAKE3 hash, small ones in full.
fn put(out: &mut BTreeMap<String, String>, name: &str, bytes: &[u8]) {
    if bytes.len() > 4096 {
        out.insert(
            format!("{name}.blake3"),
            blake3::hash(bytes).to_hex().to_string(),
        );
    } else {
        out.insert(name.to_owned(), hex(bytes));
    }
}

struct World {
    root: SymKey,
    account: AccountKeys,
    device: AccountKeys,
    recovery: RecoveryKey,
    container: SymKey,
    container2: SymKey,
}

fn world() -> World {
    let mut r = Deterministic::new("world");
    World {
        root: SymKey::generate(&mut r).unwrap(),
        account: AccountKeys::generate(&mut r).unwrap(),
        device: AccountKeys::generate(&mut r).unwrap(),
        recovery: RecoveryKey::generate(&mut r).unwrap(),
        container: SymKey::generate(&mut r).unwrap(),
        container2: SymKey::generate(&mut r).unwrap(),
    }
}

fn update_header() -> EntryHeader {
    EntryHeader {
        kind: EntryKind::Update,
        workspace: WORKSPACE,
        document: DOC,
        document_kind: 2,
        container: WORKSPACE,
        epoch: 2,
        device: DEVICE,
        through_seq: 0,
        peers: vec![7, 0x0123_4567_89ab_cdef],
    }
}

fn snapshot_header() -> EntryHeader {
    EntryHeader {
        kind: EntryKind::Snapshot,
        through_seq: 500,
        ..update_header()
    }
}

fn file_content() -> Vec<u8> {
    (0..drusite_e2ee::file::CHUNK + 1000)
        .map(|i| (i % 253) as u8)
        .collect()
}

fn generate(w: &World) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let r = &mut Deterministic::new("formats");

    // Padding.
    for len in [0usize, 1, 508, 509, 1000, 70_000] {
        out.insert(
            format!("padded_len.{len}"),
            pad::padded_len(len).to_string(),
        );
    }

    // Keys and identities.
    put(
        &mut out,
        "account.signing.public",
        &w.account.signing.public().0,
    );
    put(
        &mut out,
        "account.encryption.public",
        w.account.encryption.public().as_bytes(),
    );
    out.insert(
        "account.safety_code".into(),
        w.account.signing.public().safety_code(&USER),
    );
    put(
        &mut out,
        "account.sealed",
        &w.account.seal(&w.root, &USER, 1, r).unwrap(),
    );
    let cert = DeviceCertificate {
        user: USER,
        account_version: 1,
        device: DEVICE,
        signing: w.device.signing.public(),
        encryption: w.device.encryption.public().clone(),
        created_ms: 1_795_000_000_000,
        agent: false,
    };
    put(
        &mut out,
        "device.certificate",
        &cert.issue(&w.account.signing).unwrap(),
    );
    let next = AccountKeys::generate(&mut Deterministic::new("next account")).unwrap();
    put(
        &mut out,
        "account.key_change",
        &KeyChange::sign(next.public(USER, 2), &w.account.signing).unwrap(),
    );

    // Recovery.
    out.insert("recovery.words".into(), w.recovery.words().to_string());
    put(
        &mut out,
        "recovery.public",
        w.recovery.key_pair().public().as_bytes(),
    );
    put(
        &mut out,
        "recovery.wrapped_root",
        &wrap_key(
            w.recovery.key_pair().public(),
            WrapPurpose::RootToRecovery,
            &USER,
            &w.root,
            r,
        )
        .unwrap(),
    );

    // Container keys: a wrap to a member, the epoch chain, a document key.
    let ctx = container_context(&WORKSPACE, 2, &USER, 1);
    put(
        &mut out,
        "container.wrap",
        &wrap_key(
            w.account.encryption.public(),
            WrapPurpose::ContainerToMember,
            &ctx,
            &w.container2,
            r,
        )
        .unwrap(),
    );
    put(
        &mut out,
        "container.chain",
        &chain_seal(&w.container2, &WORKSPACE, 2, &w.container, r).unwrap(),
    );
    let dk = document_key(&w.container2, &WORKSPACE, 2, &DOC);
    put(&mut out, "document.key", dk.as_bytes());

    // Entries.
    let signer = &w.device.signing;
    put(
        &mut out,
        "entry.update",
        &seal_entry(&update_header(), &dk, signer, b"a loro update", None, r).unwrap(),
    );
    put(
        &mut out,
        "entry.snapshot",
        &seal_entry(
            &snapshot_header(),
            &dk,
            signer,
            b"a loro snapshot",
            Some(b"a version vector"),
            r,
        )
        .unwrap(),
    );

    // A two-chunk file.
    let file_key = SymKey::generate(r).unwrap();
    put(&mut out, "file.key", file_key.as_bytes());
    let sealed = seal_file(&file_key, &WORKSPACE, &file_content(), r).unwrap();
    out.insert("file.id".into(), file_id(&sealed));
    put(&mut out, "file.sealed", &sealed);

    // Approving a device.
    let n_new = sas::nonce(r).unwrap();
    let n_old = sas::nonce(r).unwrap();
    let (ns, os) = (w.device.signing.public(), w.account.signing.public());
    let new_side = Side {
        signing: &ns,
        encryption: w.device.encryption.public(),
    };
    let old_side = Side {
        signing: &os,
        encryption: w.account.encryption.public(),
    };
    put(
        &mut out,
        "approval.commitment",
        &sas::commit(new_side, &n_new),
    );
    out.insert(
        "approval.code".into(),
        sas::code(new_side, old_side, &n_new, &n_old),
    );

    // A signature, for platforms to check against each other.
    let fixed = SigningKeyPair::from_seed(&[9; 32]);
    put(
        &mut out,
        "signature.entry",
        &fixed.sign(drusite_e2ee::identity::Purpose::Entry, b"m"),
    );

    // An agent token's keys (from a fixed secret), a container key wrapped to it, and an agent
    // call's sealed summary. Drawn last, so the vectors above stay as they were.
    let token = TokenKeys::derive(&TOKEN_SECRET).unwrap();
    put(&mut out, "token.signing_public", &token.signing.public().0);
    put(
        &mut out,
        "token.encryption_public",
        token.encryption.public().as_bytes(),
    );
    put(
        &mut out,
        "token.wrap",
        &wrap_key(
            token.encryption.public(),
            WrapPurpose::ContainerToToken,
            &container_context(&WORKSPACE, 2, &TOKEN, 0),
            &w.container2,
            r,
        )
        .unwrap(),
    );
    put(
        &mut out,
        "token.summary",
        &seal_summary(&w.container2, &WORKSPACE, 2, &DOC, SUMMARY, r).unwrap(),
    );

    // An account's earlier versions' keys, sealed by the current root key (0.7.2). Drawn after
    // everything above, so those vectors stay as they were.
    let next = AccountKeys::generate(&mut Deterministic::new("next account")).unwrap();
    put(
        &mut out,
        "account.earlier",
        &seal_earlier(&w.root, &USER, 3, &[(2, &next), (1, &w.account)], r).unwrap(),
    );

    // The safety code over all of someone's keys, and the proof that encryption was turned off.
    // Neither draws anything.
    out.insert(
        "account.safety_code_v2".into(),
        safety_code_v2(&next.public(USER, 2), &[(1, w.account.signing.public())]),
    );
    put(
        &mut out,
        "container.decryption_proof",
        &prove(
            &WORKSPACE,
            &TOKEN,
            &[(1, w.container.clone()), (2, w.container2.clone())],
        ),
    );

    // What an approving device tells a new one, and which workspaces an agent token is for:
    // signatures, which draw nothing. Then what an agent's call changed, sealed.
    put(
        &mut out,
        "approval.statement",
        &statement(w).sign(&w.device.signing).unwrap(),
    );
    put(
        &mut out,
        "token.scope",
        &scope().sign(&w.account.signing).unwrap(),
    );
    put(
        &mut out,
        "token.effects",
        &seal_effects(&w.container2, &WORKSPACE, 2, &DOC, EFFECTS, r).unwrap(),
    );
    out
}

fn statement(w: &World) -> sas::Statement {
    let new = AccountKeys::generate(&mut Deterministic::new("new device")).unwrap();
    let (new_signing, approver) = (new.signing.public(), w.device.signing.public());
    sas::Statement {
        user: USER,
        account_version: 1,
        account_signing: w.account.signing.public(),
        recovery: Some(w.recovery.key_pair().public().clone()),
        device: DEVICE,
        transcript: sas::transcript(
            Side {
                signing: &new_signing,
                encryption: new.encryption.public(),
            },
            Side {
                signing: &approver,
                encryption: w.device.encryption.public(),
            },
            &[1; 32],
            &[2; 32],
        ),
    }
}

fn scope() -> Scope {
    Scope {
        user: USER,
        account_version: 1,
        token: TOKEN,
        workspaces: vec![WORKSPACE, DOC],
    }
}

const TOKEN_SECRET: [u8; 32] = [0x5a; 32];
const TOKEN: [u8; 16] = [0x66; 16];
const SUMMARY: &str = "Added a block to “Plans”";
const EFFECTS: &str = r#"[{"type":"created","page":"33333333-3333-3333-3333-333333333333"}]"#;

fn stored() -> BTreeMap<String, String> {
    STORED
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| {
            let (k, v) = l.split_once(" = ").unwrap();
            (k.to_owned(), v.to_owned())
        })
        .collect()
}

#[cfg_attr(target_family = "wasm", wasm_bindgen_test::wasm_bindgen_test)]
#[cfg_attr(not(target_family = "wasm"), test)]
fn formats_match_the_golden_vectors() {
    let made = generate(&world());
    #[cfg(not(target_family = "wasm"))]
    if std::env::var_os("UPDATE_VECTORS").is_some() {
        let mut text = String::from(
            "# drusite-e2ee golden vectors, format 1 suite 1. Made by tests/vectors.rs; never edit by hand.\n",
        );
        for (k, v) in &made {
            text.push_str(&format!("{k} = {v}\n"));
        }
        std::fs::write(concat!(env!("CARGO_MANIFEST_DIR"), "/vectors/v1.txt"), text).unwrap();
        return;
    }
    let want = stored();
    assert_eq!(
        made.keys().collect::<Vec<_>>(),
        want.keys().collect::<Vec<_>>(),
        "the set of vectors changed"
    );
    for (k, v) in &want {
        assert_eq!(&made[k], v, "vector {k} differs");
    }
}

#[cfg_attr(target_family = "wasm", wasm_bindgen_test::wasm_bindgen_test)]
#[cfg_attr(not(target_family = "wasm"), test)]
fn stored_vectors_open() {
    let w = world();
    let v = stored();
    let get = |k: &str| unhex(&v[k]);

    let account = AccountKeys::open(&w.root, &USER, 1, &get("account.sealed")).unwrap();
    assert_eq!(account.signing.public(), w.account.signing.public());
    let earlier = open_earlier(&w.root, &USER, 3, &get("account.earlier")).unwrap();
    assert_eq!(
        earlier.iter().map(|(v, _)| *v).collect::<Vec<_>>(),
        vec![2, 1]
    );
    assert_eq!(earlier[1].1.signing.public(), w.account.signing.public());

    let cert =
        DeviceCertificate::verify(&get("device.certificate"), &w.account.signing.public()).unwrap();
    assert_eq!(cert.signing, w.device.signing.public());
    KeyChange::verify(
        &get("account.key_change"),
        &w.account.signing.public(),
        &USER,
        1,
    )
    .unwrap();

    let recovery = RecoveryKey::from_words(&v["recovery.words"]).unwrap();
    let root = unwrap_key(
        &recovery.key_pair(),
        WrapPurpose::RootToRecovery,
        &USER,
        &get("recovery.wrapped_root"),
    )
    .unwrap();
    assert_eq!(root, w.root);

    let ctx = container_context(&WORKSPACE, 2, &USER, 1);
    let c2 = unwrap_key(
        &account.encryption,
        WrapPurpose::ContainerToMember,
        &ctx,
        &get("container.wrap"),
    )
    .unwrap();
    assert_eq!(c2, w.container2);
    assert_eq!(
        chain_open(&c2, &WORKSPACE, 2, &get("container.chain")).unwrap(),
        w.container
    );

    assert_eq!(
        check(
            &get("container.decryption_proof"),
            &WORKSPACE,
            2,
            &proof_key(&c2, &WORKSPACE, 2)
        ),
        Some(TOKEN)
    );

    let token = TokenKeys::derive(&TOKEN_SECRET).unwrap();
    assert_eq!(
        token.signing.public().0.to_vec(),
        get("token.signing_public")
    );
    assert_eq!(
        token.encryption.public().as_bytes(),
        get("token.encryption_public").as_slice()
    );
    let held = unwrap_key(
        &token.encryption,
        WrapPurpose::ContainerToToken,
        &container_context(&WORKSPACE, 2, &TOKEN, 0),
        &get("token.wrap"),
    )
    .unwrap();
    assert_eq!(held, w.container2);
    assert_eq!(
        open_summary(&held, &DOC, &get("token.summary")).unwrap(),
        SUMMARY
    );
    assert_eq!(
        open_effects(&held, &DOC, &get("token.effects")).unwrap(),
        EFFECTS
    );
    assert_eq!(
        Scope::verify(&get("token.scope"), &w.account.signing.public()).unwrap(),
        scope()
    );
    assert_eq!(
        sas::Statement::verify(&get("approval.statement"), &w.device.signing.public()).unwrap(),
        statement(&w)
    );

    let dk = SymKey::from_bytes(get("document.key").try_into().unwrap());
    let update = get("entry.update");
    let e = ParsedEntry::parse(&update).unwrap();
    e.verify(&w.device.signing.public()).unwrap();
    assert_eq!(e.header, update_header());
    assert_eq!(e.open(&dk).unwrap(), b"a loro update");
    let snapshot = get("entry.snapshot");
    let s = ParsedEntry::parse(&snapshot).unwrap();
    s.verify(&w.device.signing.public()).unwrap();
    assert_eq!(s.open(&dk).unwrap(), b"a loro snapshot");
    let (hb, sv) = s.detached_version().unwrap();
    assert_eq!(
        open_detached_version(&dk, hb, sv).unwrap().1,
        b"a version vector"
    );

    // The file is stored as a hash; regenerate it and open it.
    let r = &mut Deterministic::new("file check");
    let key = SymKey::from_bytes(get("file.key").try_into().unwrap());
    let sealed = seal_file(&key, &WORKSPACE, &file_content(), r).unwrap();
    assert_eq!(
        open_file(&key, &WORKSPACE, &sealed).unwrap(),
        file_content()
    );
}
