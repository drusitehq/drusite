// SPDX-License-Identifier: AGPL-3.0-or-later

//! The messages. Written with prost's derives rather than generated, so building needs no
//! `protoc`; the tags below are the wire format and never change.

/// What kind of document a subscription is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, prost::Enumeration)]
#[repr(i32)]
pub enum DocKind {
    Unspecified = 0,
    /// The workspace document: the page tree.
    Workspace = 1,
    Page = 2,
    /// A restricted tree: pages that aren't for everyone in the workspace, which only the people
    /// it's shared with may subscribe to.
    Tree = 3,
}

/// Anything a device sends.
#[derive(Clone, PartialEq, prost::Message)]
pub struct ClientMessage {
    #[prost(oneof = "client_message::Body", tags = "1, 2, 3, 4, 5, 6, 7")]
    pub body: Option<client_message::Body>,
}

pub mod client_message {
    #[derive(Clone, PartialEq, prost::Oneof)]
    pub enum Body {
        #[prost(message, tag = "1")]
        Subscribe(super::Subscribe),
        #[prost(message, tag = "2")]
        Unsubscribe(super::Unsubscribe),
        #[prost(message, tag = "3")]
        Push(super::Push),
        #[prost(message, tag = "4")]
        Ping(super::Ping),
        /// Protocol 2: a snapshot of an encrypted document is missing changes this device
        /// knows the server had.
        #[prost(message, tag = "5")]
        BadSnapshot(super::BadSnapshot),
        /// Protocol 2: a container's current key, wrapped to people waiting for it
        /// ([`super::KeyWork::waiting`]).
        #[prost(message, tag = "6")]
        ShareKeys(super::ShareKeys),
        /// Protocol 2: a container's next epoch, wrapped to everyone who keeps access
        /// ([`super::KeyWork::rotate`]).
        #[prost(message, tag = "7")]
        Rotate(super::Rotate),
    }
}

/// Anything the server sends.
#[derive(Clone, PartialEq, prost::Message)]
pub struct ServerMessage {
    #[prost(oneof = "server_message::Body", tags = "1, 2, 3, 4, 5, 6, 7, 8")]
    pub body: Option<server_message::Body>,
}

pub mod server_message {
    #[derive(Clone, PartialEq, prost::Oneof)]
    pub enum Body {
        #[prost(message, tag = "1")]
        Welcome(super::Welcome),
        #[prost(message, tag = "2")]
        Updates(super::Updates),
        #[prost(message, tag = "3")]
        Subscribed(super::Subscribed),
        #[prost(message, tag = "4")]
        Ack(super::Ack),
        #[prost(message, tag = "5")]
        Error(super::Error),
        #[prost(message, tag = "6")]
        Pong(super::Pong),
        /// Protocol 2: key work this device can do for an encrypted workspace.
        #[prost(message, tag = "7")]
        KeyWork(super::KeyWork),
        /// Protocol 2: proof that people turned encryption off, before the server says a document
        /// this device seals isn't sealed there.
        #[prost(message, tag = "8")]
        TurnedOff(super::TurnedOff),
    }
}

/// See [`server_message::Body::TurnedOff`].
#[derive(Clone, PartialEq, prost::Message)]
pub struct TurnedOff {
    /// Each a `drusite_e2ee::proof`, which names its container.
    #[prost(bytes = "vec", repeated, tag = "1")]
    pub proofs: Vec<Vec<u8>>,
}

/// The server's first message.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Welcome {
    #[prost(uint32, tag = "1")]
    pub protocol_version: u32,
    /// The server's version, for logs and the apps' About section.
    #[prost(string, tag = "2")]
    pub server_version: String,
    #[prost(uint32, tag = "3")]
    pub max_frame_bytes: u32,
}

/// Start syncing a document.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Subscribe {
    /// The document's ID: 16 bytes, a UUID.
    #[prost(bytes = "vec", tag = "1")]
    pub doc: Vec<u8>,
    /// The workspace it belongs to (for the workspace document, its own ID).
    #[prost(bytes = "vec", tag = "2")]
    pub workspace: Vec<u8>,
    #[prost(enumeration = "DocKind", tag = "3")]
    pub kind: i32,
    /// The highest server sequence number the device has imported; 0 for none.
    #[prost(uint64, tag = "4")]
    pub after_seq: u64,
    /// The document's first snapshot, for a document the server may not have yet. Ignored if it
    /// already exists.
    #[prost(bytes = "vec", tag = "5")]
    pub create: Vec<u8>,
    /// For a new page: the restricted tree it's listed in (16 bytes), so only the people who
    /// have that tree can reach it. Empty for a page of the workspace's own tree.
    #[prost(bytes = "vec", tag = "6")]
    pub tree: Vec<u8>,
    /// Protocol 2: the document is end-to-end encrypted, so `create` and every push are sealed
    /// entries (`drusite-e2ee`'s format), not Loro updates.
    #[prost(bool, tag = "7")]
    pub encrypted: bool,
    /// Protocol 2, for a new encrypted workspace: its first key, wrapped to its creator.
    #[prost(message, repeated, tag = "8")]
    pub create_keys: Vec<ContainerKey>,
    /// For a restricted tree the server doesn't have (it lost it), made again from this device's
    /// copy (`create`): every member had it too, as this (`editor` or `viewer`). Empty when only
    /// some people did.
    #[prost(string, tag = "9")]
    pub everyone: String,
}

/// A container's key at an epoch, wrapped to one person's account key (docs/phase11.md §3.1).
#[derive(Clone, PartialEq, prost::Message)]
pub struct ContainerKey {
    /// The workspace or restricted tree it opens (16 bytes).
    #[prost(bytes = "vec", tag = "1")]
    pub container: Vec<u8>,
    #[prost(uint32, tag = "2")]
    pub epoch: u32,
    /// The account key version it's wrapped to.
    #[prost(uint32, tag = "3")]
    pub account_version: u32,
    #[prost(bytes = "vec", tag = "4")]
    pub wrapped: Vec<u8>,
    /// The key of the epoch before, sealed by this one (empty for the first).
    #[prost(bytes = "vec", tag = "5")]
    pub chain: Vec<u8>,
    /// Who it's wrapped to (16 bytes), when a device sends it for someone else.
    #[prost(bytes = "vec", tag = "6")]
    pub user: Vec<u8>,
}

/// A person's account public keys at their current version, and every signed step from their
/// first version to it, so a device can follow them from whatever version it trusts.
#[derive(Clone, PartialEq, prost::Message)]
pub struct AccountKeys {
    #[prost(bytes = "vec", tag = "1")]
    pub user: Vec<u8>,
    #[prost(uint32, tag = "2")]
    pub version: u32,
    #[prost(bytes = "vec", tag = "3")]
    pub signing_public: Vec<u8>,
    #[prost(bytes = "vec", tag = "4")]
    pub encryption_public: Vec<u8>,
    /// Each later version's key change, signed by the version before it: `steps[i]` takes
    /// version `i + 1` to `i + 2`. Empty where that version was a reset (unsigned).
    #[prost(bytes = "vec", repeated, tag = "5")]
    pub steps: Vec<Vec<u8>>,
    /// The signing key of each version, from 1 (to check old certificates).
    #[prost(bytes = "vec", repeated, tag = "6")]
    pub signing_history: Vec<Vec<u8>>,
}

/// Work on an encrypted workspace's keys that this device can do (docs/phase11.md §5.1, §5.5).
#[derive(Clone, PartialEq, prost::Message)]
pub struct KeyWork {
    #[prost(bytes = "vec", tag = "1")]
    pub workspace: Vec<u8>,
    #[prost(bytes = "vec", tag = "2")]
    pub container: Vec<u8>,
    /// The container's current epoch.
    #[prost(uint32, tag = "3")]
    pub epoch: u32,
    /// People with access who have no wrap of the current key yet.
    #[prost(message, repeated, tag = "4")]
    pub waiting: Vec<AccountKeys>,
    /// The key is due to be replaced (someone lost access): make the next epoch for `keep`.
    #[prost(bool, tag = "5")]
    pub rotate: bool,
    /// Everyone who keeps access, for a rotation.
    #[prost(message, repeated, tag = "6")]
    pub keep: Vec<AccountKeys>,
    // Tag 7 is retired (0.3.1); don't reuse it.
    /// Live agent tokens that may read this container (docs/security/e2ee.md §6.9): each one's
    /// certificate, signed by its person's account key, which names the token's encryption key.
    /// For a rotation, the new key goes to each of them too; otherwise these have no wrap of the
    /// current key yet.
    #[prost(message, repeated, tag = "8")]
    pub tokens: Vec<DeviceCertificate>,
}

/// See [`client_message::Body::ShareKeys`].
#[derive(Clone, PartialEq, prost::Message)]
pub struct ShareKeys {
    #[prost(bytes = "vec", tag = "1")]
    pub workspace: Vec<u8>,
    #[prost(message, repeated, tag = "2")]
    pub keys: Vec<ContainerKey>,
    // Tag 3 is retired (0.3.1); don't reuse it.
    /// Keys wrapped to agent tokens' own keys (`user` is the token, 16 bytes).
    #[prost(message, repeated, tag = "4")]
    pub token_keys: Vec<ContainerKey>,
}

/// See [`client_message::Body::Rotate`].
#[derive(Clone, PartialEq, prost::Message)]
pub struct Rotate {
    #[prost(bytes = "vec", tag = "1")]
    pub workspace: Vec<u8>,
    #[prost(bytes = "vec", tag = "2")]
    pub container: Vec<u8>,
    /// The new epoch.
    #[prost(uint32, tag = "3")]
    pub epoch: u32,
    /// The previous epoch's key, sealed by the new one.
    #[prost(bytes = "vec", tag = "4")]
    pub chain: Vec<u8>,
    /// The new key, wrapped to each person who keeps access (with `user` set).
    #[prost(message, repeated, tag = "5")]
    pub keys: Vec<ContainerKey>,
    /// The new key, wrapped to each live agent token that may read the container (`user` is the
    /// token).
    #[prost(message, repeated, tag = "6")]
    pub token_keys: Vec<ContainerKey>,
}

/// A device's certificate, so another device can check what it signed.
#[derive(Clone, PartialEq, prost::Message)]
pub struct DeviceCertificate {
    /// The device (its sign-in grant, 16 bytes).
    #[prost(bytes = "vec", tag = "1")]
    pub device: Vec<u8>,
    #[prost(bytes = "vec", tag = "2")]
    pub user: Vec<u8>,
    #[prost(uint32, tag = "3")]
    pub account_version: u32,
    #[prost(bytes = "vec", tag = "4")]
    pub certificate: Vec<u8>,
    /// An agent token's: which workspaces it was made for, signed by its person's account key
    /// (`drusite_e2ee::token::Scope`). Empty for a device's, and for a token made before 0.14.1.
    #[prost(bytes = "vec", tag = "5")]
    pub scope: Vec<u8>,
}

/// An encrypted document's log was folded into a snapshot: its header and sealed version
/// vector, so a device can check it covers everything without downloading it.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Compacted {
    #[prost(uint64, tag = "1")]
    pub through_seq: u64,
    #[prost(bytes = "vec", tag = "2")]
    pub header: Vec<u8>,
    #[prost(bytes = "vec", tag = "3")]
    pub sealed_version: Vec<u8>,
}

/// See [`client_message::Body::BadSnapshot`].
#[derive(Clone, PartialEq, prost::Message)]
pub struct BadSnapshot {
    #[prost(bytes = "vec", tag = "1")]
    pub doc: Vec<u8>,
    #[prost(uint64, tag = "2")]
    pub through_seq: u64,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Unsubscribe {
    #[prost(bytes = "vec", tag = "1")]
    pub doc: Vec<u8>,
}

/// A change to a subscribed document: a Loro update.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Push {
    #[prost(bytes = "vec", tag = "1")]
    pub doc: Vec<u8>,
    /// Chosen by the device, echoed in the [`Ack`] or [`Error`].
    #[prost(uint64, tag = "2")]
    pub push_id: u64,
    #[prost(bytes = "vec", tag = "3")]
    pub update: Vec<u8>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Ping {
    #[prost(uint64, tag = "1")]
    pub nonce: u64,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Pong {
    #[prost(uint64, tag = "1")]
    pub nonce: u64,
}

/// One stored entry of a document's log.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Entry {
    #[prost(uint64, tag = "1")]
    pub seq: u64,
    /// A Loro update, or a snapshot covering everything up to `seq`.
    #[prost(bytes = "vec", tag = "2")]
    pub data: Vec<u8>,
    #[prost(bool, tag = "3")]
    pub snapshot: bool,
}

/// Entries of a document the device doesn't have yet, in order.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Updates {
    #[prost(bytes = "vec", tag = "1")]
    pub doc: Vec<u8>,
    #[prost(message, repeated, tag = "2")]
    pub entries: Vec<Entry>,
    /// Who wrote changes the device hasn't been told about yet (for history). Only to those
    /// who may see history.
    #[prost(message, repeated, tag = "3")]
    pub peers: Vec<PeerAuthor>,
    /// Protocol 2: the entries are sealed entries of an encrypted document.
    #[prost(bool, tag = "4")]
    pub encrypted: bool,
    /// Protocol 2: keys for the document's container this connection hasn't been sent yet.
    #[prost(message, repeated, tag = "5")]
    pub keys: Vec<ContainerKey>,
    /// Protocol 2: certificates of the devices that sealed these entries, not sent yet.
    #[prost(message, repeated, tag = "6")]
    pub certificates: Vec<DeviceCertificate>,
    /// Protocol 2: the log was compacted past what this device has.
    #[prost(message, optional, tag = "7")]
    pub compacted: Option<Compacted>,
    /// Protocol 2: the account keys of the people whose devices' certificates are here.
    #[prost(message, repeated, tag = "8")]
    pub accounts: Vec<AccountKeys>,
}

/// Who a Loro peer of a document is: the person and the device or agent that pushed its
/// changes.
#[derive(Clone, PartialEq, prost::Message)]
pub struct PeerAuthor {
    #[prost(uint64, tag = "1")]
    pub peer: u64,
    /// `{"name", "email", "device", "agent"}`, as JSON.
    #[prost(string, tag = "2")]
    pub author: String,
}

/// The catch-up for a [`Subscribe`] is complete; live updates follow.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Subscribed {
    #[prost(bytes = "vec", tag = "1")]
    pub doc: Vec<u8>,
    /// The server's newest sequence number for the document.
    #[prost(uint64, tag = "2")]
    pub head_seq: u64,
    /// The server made the document from this subscription's snapshot.
    #[prost(bool, tag = "3")]
    pub created: bool,
    /// The device may push; otherwise it can only read.
    #[prost(bool, tag = "4")]
    pub writable: bool,
    /// Every version the server's log of the document holds (a Loro version vector). The
    /// device pushes whatever goes beyond it. Empty for a page that doesn't exist yet.
    #[prost(bytes = "vec", tag = "5")]
    pub version: Vec<u8>,
    /// Who wrote the document's changes, for history (see [`Updates::peers`]).
    #[prost(message, repeated, tag = "6")]
    pub peers: Vec<PeerAuthor>,
    /// Protocol 2: the document is end-to-end encrypted.
    #[prost(bool, tag = "7")]
    pub encrypted: bool,
    /// Protocol 2: the log is long enough that this device should compact it.
    #[prost(bool, tag = "8")]
    pub compact_wanted: bool,
}

/// A [`Push`] is stored.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Ack {
    #[prost(bytes = "vec", tag = "1")]
    pub doc: Vec<u8>,
    #[prost(uint64, tag = "2")]
    pub push_id: u64,
    #[prost(uint64, tag = "3")]
    pub seq: u64,
    /// Protocol 2: the log of this encrypted document is long; this device should compact it.
    #[prost(bool, tag = "4")]
    pub compact_wanted: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, prost::Enumeration)]
#[repr(i32)]
pub enum ErrorCode {
    Unspecified = 0,
    /// The message couldn't be understood.
    BadRequest = 1,
    /// Not allowed to read, write or create the document.
    Forbidden = 2,
    /// The workspace doesn't exist, and the subscription didn't create it. (A subscription to
    /// a page that doesn't exist yet waits for it instead.)
    NotFound = 3,
    /// The update isn't a valid Loro update.
    InvalidUpdate = 4,
    /// Too big.
    TooLarge = 5,
    /// A push for a document that isn't subscribed.
    NotSubscribed = 6,
    /// Something went wrong on the server; try again later.
    Internal = 7,
    /// The update builds on changes the server doesn't have. [`Error::version`] says what it
    /// has; push again from there.
    MissingDependencies = 8,
    /// Protocol 2: the document is end-to-end encrypted, and this app speaks protocol 1.
    NeedsUpdate = 9,
    /// Protocol 2: sealed with a key that has been replaced. Seal with the current one.
    StaleEpoch = 10,
    /// Protocol 2: a sealed entry that doesn't check out (header, device or signature).
    BadEntry = 11,
    /// Protocol 2: the document is end-to-end encrypted; subscribe to it as encrypted.
    Encrypted = 12,
    /// Protocol 2: the document isn't encrypted yet (its workspace is being converted,
    /// docs/phase11.md §8); subscribe to it as standard.
    Standard = 13,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Error {
    #[prost(enumeration = "ErrorCode", tag = "1")]
    pub code: i32,
    #[prost(string, tag = "2")]
    pub message: String,
    /// The document it's about, if any.
    #[prost(bytes = "vec", tag = "3")]
    pub doc: Vec<u8>,
    /// The push it's about, if any.
    #[prost(uint64, tag = "4")]
    pub push_id: u64,
    /// For [`ErrorCode::MissingDependencies`]: every version the server's log holds.
    #[prost(bytes = "vec", tag = "5")]
    pub version: Vec<u8>,
}

impl ClientMessage {
    pub fn new(body: client_message::Body) -> Self {
        Self { body: Some(body) }
    }
}

impl ServerMessage {
    pub fn new(body: server_message::Body) -> Self {
        Self { body: Some(body) }
    }
}
