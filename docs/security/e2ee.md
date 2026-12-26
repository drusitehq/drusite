# End-to-end encryption in Drusite

This is the design as built: who it defends against, what your server can and can't see, every
key and format, and what it doesn't promise. The code is in `crates/drusite-e2ee` (formats, no
I/O), `crates/drusite-core` (devices) and `crates/drusite-server` (the server's checks). The plan
it was built from, with the reasons for each choice, is `docs/phase11.md`.

To report a vulnerability, see [`SECURITY.md`](../../SECURITY.md). For reviewers:
[`review.md`](review.md).

## Status

- **Format 1, suite 1.** This is the format 0.1 ships with. From 0.1 a format changes only
  through its format and suite bytes, and every 0.x app reads every format any 0.x app wrote.
- **No independent review yet.** The design and `drusite-e2ee` are waiting for one. Until then,
  treat this as a careful design that nobody outside the project has checked.
- **Dependencies.** The newer cryptography crates (`hpke`, `x-wing`, `ml-kem` and the crates
  they need) are `cargo vet` exemptions, not audits.

## 1. Encrypted or standard, per workspace

Each workspace is one or the other, and its owners can convert it either way.

- **Standard**: the server can read the workspace, so its search, Ask, agents over `/mcp`,
  meeting jobs and analytics work there. It's encrypted at rest with the server's own keys.
- **End-to-end encrypted**: the server stores ciphertext it can't open. Only the members'
  devices hold keys. An agent token a member makes carries a key too, which the server can use
  only while that token is presented (§6.9).

## 2. Threat model

**Defended against:**

- **The server's operator**, and anyone who gets what the server has: the database, its backups,
  the S3 bucket, the key source, the server's memory and logs.
- **Someone removed** from a workspace or a page. They can't read anything written after their
  removal, even with a copy of the database.
- **A member forging edits.** Every entry is signed by the device that wrote it, and each device
  is certified by its person's account key, so history's "who changed this" holds even against
  a member who has the workspace's key. The names beside two people's answers to choose from rest
  on the same changes: what the page itself says of who wrote an answer is only used to find the
  change where they did, and someone is named only if the line read just so when they had typed it.
  Otherwise it says "Someone".
- **The network**: TLS, and DPoP-bound tokens.

**Not defended against:**

- **A compromised, unlocked device.** It holds the keys and the notes.
- **Whoever holds an agent token you make for an encrypted workspace**, and **whoever controls
  the running server while an agent uses it**: either can read that workspace (§6.9).
- **A server that changes the code it serves to the browser.** The web app comes from the
  server, and an operator who changes it can take keys from that browser. The desktop and phone
  apps are signed builds from GitHub releases and run no code from the server.
- **A server that lies about someone's public key**, unless you compare safety codes (§6.4), or
  about a workspace's key the first time a device gets one (§8).
- **Availability.** A server can refuse, delay or withhold updates. Devices notice some of this
  (§8) but can't prevent it.

## 3. What the operator can and can't see

| | Encrypted workspace | Standard workspace |
|---|---|---|
| Page text, titles, icons, properties, database columns, views and values | No | Yes |
| The page tree, the sidebar's order, the trash | No | Yes |
| The workspace's name and icon | No | Yes |
| Canvas content, journal entries, meeting audio, transcripts and summaries | No | Yes |
| Attachment contents and file names | No | Yes |
| Version history's content, and named versions' names | No | Yes |
| Ask questions and answers, search queries | Only what each request needs, while the server's AI reads pages when asked (on unless an owner turns it off) | Yes |
| Who is a member and their role; guests; who has which private or shared tree | Yes: the server enforces access | Yes |
| How many documents there are, and which tree each page belongs to | Yes, as opaque IDs | Yes |
| Each document's and file's size, to within padding (§5.7) | Yes | Yes |
| When each device pushes to which document, and from which address | Yes | Yes |
| Loro peer IDs (random 64-bit numbers), and which device each belongs to | Yes | Yes |
| Page views, if an owner turns Analytics on (off by default when encrypted) | By document ID only | Yes |
| Published pages | Yes: publishing uploads a readable copy, never of a private or shared page that only shows under it | Yes |
| What an agent reads | Only while an agent presents a token a member made for it (§6.9), in that request's memory. | Yes, through `/mcp` |

So an operator learns a workspace's shape: who works with whom, how many pages there are, how big
they are and when they change. Not what they say.

## 4. Keys

```
Recovery key (24 words; only you hold it)
  └─ opens → Account root key (ARK), versioned
Device key pairs (one per device; the private half never leaves it)
  └─ receive the ARK when another of your devices approves them
ARK
  └─ seals → the account's identity keys:
       • signing key pair (Ed25519): certifies devices, signs key changes
       • encryption key pair (X-Wing: X25519 + ML-KEM-768): receives container keys
       • the account container seed: your own sealed document (Ask chats)
Container keys (32 bytes, one per epoch), one per:
  • encrypted workspace (its workspace document and its pages)
  • private or shared tree (private pages, pages shared with some people, guests' pages)
  └─ wrapped to each member's account encryption key (HPKE)
  └─ each epoch seals the epoch before it, so history stays readable
Document keys = HKDF(container key at epoch e, container ‖ e ‖ document): derived, never stored
Attachment keys: random per file, kept in the block that shows the file
```

- **The root key is the one thing a device needs.** A new device gets it once, from another of
  your devices or from the recovery key, and unwraps everything else from the server.
- **The recovery key is a key pair.** The 24 words are the private half. The public half is
  stored with the account, so a device can wrap a new root key to it without knowing the words.
- **Container keys are wrapped per person, not per device.** Adding a device touches no
  workspace.
- **Document keys are derived.** Rotating a container's key changes every page's key at once.
- **Agent tokens never get the root key.** They get only the current keys of the workspaces they
  were made for, wrapped to their own key (§6.9).
- **Earlier versions travel with the current one.** Each version's root key also seals the
  private keys of every version before it (§5.3), so a device approved or recovered after the
  keys were replaced checks certificates signed by the earlier keys, as the devices that lived
  through the change do (§6.10).

**Where keys live**: inside each device's SQLCipher store, whose own key is in the platform's key
store (Keychain, Credential Manager, Secret Service, Keystore), or for the browser wrapped by a
non-extractable WebCrypto key in its OPFS store. Keys in memory are zeroed when dropped. Signing
in with any method (password, passkey, OIDC, magic link, an operator's recovery link) never
gives keys: they come only from an approved device or the recovery key.

## 5. Formats

Every format starts with a **format byte** (1) and a **suite byte** (1). Suite 1 is
XChaCha20-Poly1305, Ed25519 and HKDF-SHA256, with HPKE (RFC 9180, base mode) using X-Wing,
HKDF-SHA256 and ChaCha20-Poly1305 for wraps. IDs are 16-byte UUIDs. Integers are big-endian.
Every key derivation and signature uses a label of its own (`drusite … v1`), so no key or
signature made for one purpose is valid for another.

### 5.1 Sealed entry (`entry.rs`)

One Loro update or snapshot of an encrypted document, as the server stores it.

```
format u8 ‖ suite u8 ‖ kind u8 (update | snapshot) ‖ workspace [16] ‖ document [16]
  ‖ document kind u8 ‖ container [16] ‖ epoch u32 ‖ device [16] ‖ through_seq u64
  ‖ peers: u16 count, u64 each
  ‖ sealed Loro bytes: u32 length, nonce [24] ‖ ciphertext ‖ tag [16]
  ‖ sealed version vector (snapshots only): u32 length, nonce ‖ ciphertext ‖ tag
  ‖ signature [64]
```

- The **header** (everything before the sealed parts) is in clear, so the server checks it
  without a key. It's the associated data of both sealed parts (labels `drusite entry data v1`
  and `drusite entry version v1`), so an entry moved to another document, container, epoch,
  device or peer set doesn't open.
- Sealed with the document key, under a random 192-bit nonce. The Loro bytes are padded first.
- The **signature** is the device's Ed25519 signature over every byte before it, framed as
  `drusite signature v1\0 ‖ purpose (1: entry) ‖ bytes`.

### 5.2 Wraps (`wrap.rs`)

A key, or a small message, sealed to someone's X-Wing public key with HPKE:

```
format u8 ‖ suite u8 ‖ encapsulated key [1120] ‖ ciphertext
```

HPKE's `info` is `drusite wrap v1\0 ‖ purpose u8 ‖ context`, so a wrap can't be replayed for
another purpose or place:

| Purpose | Value | Context |
|---|---|---|
| Root key to a device (approval) | 1 | user, root key version, device |
| Root key to the recovery key | 2 | user, root key version |
| Container key to a member | 3 | container, epoch, user, their key version |
| (retired in 0.3.1; never reused) | 4 | |
| A server-made result to an account (opt-in meeting notes) | 5 | job, user, their key version |
| Container key to an agent token (§6.9) | 6 | container, epoch, token, 0 |

**The epoch chain**: each epoch's key seals the previous epoch's key (associated data `drusite
epoch chain v1`, the container and the epoch), so whoever holds the current key can read the
whole history and nobody needs a wrap per epoch.

### 5.3 Identity (`identity.rs`)

- **Account keys sealed by the root key**: the signing seed, the encryption seed and the
  container seed, sealed with XChaCha20-Poly1305 under the root key (associated data `drusite
  account keys v1`, the user and version).
- **Device certificate**: the account's signature over the user, the account key version that
  signs it, the device ID, the device's signing and encryption public keys, when it was made,
  and whether it's an agent token's (§6.9). Devices check every entry's signer against a
  certificate from that person's current or a previous key version.
- **Agent token scope** (0.14.1): the account's signature over the user, the key version that signs it,
  the token's ID and the workspaces it's for, sorted (§6.9).
- **Key change**: a new key version, signed by the previous signing key, so the people you share
  with accept it without a warning.
- **Earlier account keys sealed by the root key** (0.7.2): for each version before this one, its
  number and its three seeds, sealed with XChaCha20-Poly1305 under this version's root key
  (associated data `drusite earlier account keys v1`, the user and this version). A rotation
  carries it; a device that holds earlier versions gives it for an account rotated before 0.7.2
  (`POST /api/v1/account/keys/earlier`). A reset carries none.

### 5.4 Safety codes

30 digits in six groups of five, from 5,200 rounds of SHA-512, as Signal makes its half of a
safety number. Version 2 (0.14) covers every key a device trusts of someone:

```
SHA-512( "drusite safety code v2\0" ‖ user [16] ‖ version u32 ‖ signing key [32]
  ‖ u64 length, encryption key ‖ u64 count, then each earlier signing key: version u32 ‖ key [32] )
```

then 5,199 rounds over the digest and the signing key. The earlier signing keys are those signed
steps (§5.3) lead from to the current one: what their devices' older certificates are checked with.
A person's own device makes the code from the keys it holds, and shows none while it lacks one of
those (§6.10).

Version 1 (`drusite safety code v1\0`, the signing key and the user's ID) said nothing of the
encryption key, so a server could pass on the real signing key with an encryption key of its own and
the codes still matched. **The two versions don't match each other: both people need 0.14 or later
to compare codes.** Someone marked as verified before 0.14 stays trusted, and shows as not
verified until their new code is compared.

Devices pin each person's keys the first time they see them. A later version must be signed by the
previous one. One that isn't shows "safety code changed", and nothing is shared with it until
someone accepts it. Accepting (or marking as verified) names the code that was on screen, and is
refused if the keys behind it have changed since.

### 5.5 Approving a new device (`sas.rs`)

Numeric comparison with a commitment, the pattern of Bluetooth pairing and ZRTP:

1. The new device makes its keys and a random nonce, and sends its public keys with a
   commitment, a hash (`drusite approval commitment v1\0`) of its nonce and keys.
2. The approving device sends a random nonce of its own.
3. The new device reveals its nonce, and the approving device checks it against the commitment.
4. Both show a six-digit code from HKDF-SHA256 (`drusite approval code v1`) over both keys and
   both nonces. The person compares the codes, says on both devices that they match, and approves.
   The approving device then wraps the root key to the new device (purpose 1), certifies it, and
   signs a statement for it.

**The statement** (0.14.1) is what the new device goes by, not the server, for whose account it joins:
the user, the account's key version and signing key, the recovery key's public half, the new
device's ID, and a hash of the whole exchange (`drusite approval transcript v1\0`, both devices' keys
and both nonces). It's signed with the approving device's own key, which the compared code covers. The
new device takes keys only when

- the person said on it, too, that the codes match. If they differ, the approving device is told so by
  the person, but could tell the new one only through the server;
- the statement is signed by the device whose code it showed, and is of this exchange; and
- the account the server gives has that signing key, or one that signed steps lead to from it (the
  keys can be replaced in between).

Otherwise it takes nothing, says so, and asks again. So approving needs 0.14.1 or later on both devices
and the server.

The approving device keeps the request as it was in step 2 (the device's ID, keys and commitment)
from the moment it sends its nonce, and the revealed nonce from the moment it shows a code. It
approves exactly those: if what the server gives it differs in anything, it refuses.

The new device likewise keeps the approver's keys and nonce from the moment it reveals its own nonce,
and shows its code to that one only.

The new device is bound to its nonce before it sees the approver's, so a server in the middle
gets one guess at a six-digit code, one in a million, rather than a search. A request lasts 30
minutes (10 before 0.8.0). A device that took a request up and didn't finish can hand it back
(`POST /api/v1/account/approvals/<id>/release`). Once the new device has revealed its nonce, that
request ends (as `restart`) instead of meeting another approver's nonce, and the new device asks
again with a new commitment, so a server in the middle never gets a second guess.

### 5.6 The recovery key (`recovery.rs`)

32 random bytes written as 24 words from the BIP-39 English list (the last word carries a
checksum). They're the seed (HKDF, `drusite recovery key v1`) of an X-Wing key pair. The server
keeps the public half and the root key wrapped to it (purpose 2). A passphrase was ruled out: a
passphrase-wrapped key on the server could be guessed offline by its operator.

Each device also keeps the public half itself: as it made it, used it, or first saw it. Replacing the
account's keys (§6.3) wraps the new root key to that one only. If the server names another, because
the recovery key was replaced on another device or because the server is lying, the device can't
tell which, so it refuses and asks the person to make a new recovery key on it first.

### 5.7 Padding (`pad.rs`)

Everything sealed is padded to at least 512 bytes, then with Padmé, which reveals O(log log L)
bits of a length L at a cost of at most 12%.

### 5.8 Attachments (`file.rs`)

STREAM over XChaCha20-Poly1305 in 64 KiB chunks, each authenticated and the last marked as last,
so a file can't be cut short, reordered or spliced. Each file has its own random key, kept in the
block that shows it, inside the sealed page.

```
format u8 ‖ suite u8 ‖ nonce prefix [19]
  ‖ chunk 0: length and padded length, u64 each (+ tag)
  ‖ chunks 1…n: the padded content, 64 KiB each (+ tag), the last marked last
```

The file's ID is the BLAKE3 hash of the sealed bytes, so the server can still check a file is
stored under its own name. Chunk 0 comes first so audio and video can seek.

### 5.9 Proof that encryption was turned off (`proof.rs`)

```
format u8 ‖ suite u8 ‖ container [16] ‖ id [16] ‖ count u16 ‖ count × (epoch u32 ‖ MAC [32])
```

Each MAC is HMAC-SHA256 over `drusite decryption proof v1\0 ‖ container ‖ epoch ‖ id`, under a key
derived from the container's key at that epoch (HKDF, `drusite decryption proof key v1`, the
container and the epoch). The ID is random, one for each time encryption is turned off. There's a
line for each epoch the maker holds (the newest 256), and a device checks the one for the newest epoch
**it** holds, and no other: someone removed holds older ones. See §6.6.

## 6. Protocols

### 6.1 Sync (protocol 2)

Encrypted documents sync over `drusite.sync.v2`. Devices push sealed entries; the server stores
them as they are. Before storing one, the server checks, without keys:

- the header's workspace, document and container are where the push says;
- the epoch is the container's current one;
- the device is a certified, signed-in device of a member who may edit there;
- the signature verifies;
- the declared Loro peers belong to that device (a peer ID can't be claimed by two devices).

Devices check the same things and also open the entry: one that doesn't open, or whose signer
isn't certified, is quarantined, never imported.

Whether a document is sealed at all is the device's to know, not the server's to say (§6.6): for one
that is, it sends nothing readable, whatever version the server claims to hold, and takes no
update that isn't a signed entry. A page is sent only for the workspace it belongs to, whatever a
workspace's tree lists. One that a private or shared tree lists is sealed under that tree's key, even
if someone lists it in the workspace too: only the tree's people can take it out of the tree.

An update that can't be applied (it would change what's written once, when a document is made, or
isn't a Loro update) is left out, and the device goes on with the rest. For standard documents the
server refuses one like that when it's pushed; it can't look into a sealed one.

Keys travel in sync too: the container keys a connection needs (wrapped to the member), and the
certificates of the devices whose entries it gets. **A wrap says nothing of who made it**, since
anyone can seal to a public key. So a device that holds a container's key takes another only if the
epoch chain (§5.2) leads from it back to the newest key held, which takes someone who had that key;
it then takes the epochs between, too, however many it missed. It never replaces a key it holds. If
the server sends a key that nothing ties to the one held, the device seals nothing under that
container, and for the workspace's own key it stops syncing and says so. Three cases beside that:

- **A server that lost a container** (its data is gone) gets it back from a device at epoch 1, with
  the newest key the device held, so the other devices recognise it.
- **Signed out and in again on the same server**, a device has no keys, but keeps what checks a proof
  (§5.9) made with them. That opens nothing, and the key it's given must match it.
- **This account's own document** starts with a key made from the account's container seed, which a
  device checks when it holds every version of the account's keys.

### 6.2 Compaction and history

The server can't merge ciphertext, so devices compact: a device writes a sealed snapshot of a
document and the server replaces the log it covers. A device checks afterwards that the snapshot
covers what it knows the server held **up to the snapshot's sequence number**: entries the server
sent it, and its own pushes the server stored, through `through_seq`. Changes logged after a
snapshot aren't in it and needn't be; 0.3.0 counted them, and reported good snapshots as bad.
Replaced entries are kept 14 days, so a bad snapshot can be healed. Version history survives: it's
in the Loro document.

The server takes a reported snapshot away only if every entry it replaced is still there (from
the previous snapshot, or from the first entry). Otherwise the snapshot is the only copy of the
document's start, and it's kept. A document whose log doesn't start at 1 and has no snapshot
covering the rest (as 0.3.0 could leave one) is **healed by the next device that holds it**: when
a device that may edit it subscribes, the server asks it for a snapshot (`compact_wanted`), lifts
any `bad_compactor` mark, and the device's snapshot of everything it has becomes the base again.

A snapshot declares no peers, and is trusted as written by a member who may edit. A member with
the key could hide forged changes in one. This is listed for the independent review.

### 6.3 Sharing, removal and rotation

The server can't make a wrap, so devices do the key work. When a device that may share connects,
the server sends it `KeyWork`: people waiting for a container's key, or a key due to rotate. It
answers with `ShareKeys` (wraps of the current key to the people waiting) or `Rotate` (a new
epoch, sealing the previous one, wrapped to exactly the people with access). The server checks
both: wraps only to people with access, from someone who has it and holds the current key, and a
new epoch from one of the people with access, to exactly them. A read-only sign-in does no key work.

The device checks what it's asked, too. It gives only the current key, only of the workspace being
synced or a tree of it, never to someone whose keys changed unaccepted, and a tree's key never to an
agent token. The key of the account's own document (Ask chats) goes to the account alone.

A key is due to rotate when someone loses access: removed from the workspace (every container in
it rotates), taken off a page (that page's tree), a device removed, an agent token revoked or rotated, or an
account deleted. The first member's device online does it. The wraps of whoever lost access are
deleted at the same moment, and giving out a key and taking away access wait for each other, so a
new key never goes to someone whose removal is under way.

**Removing several devices at once** replaces the keys once. Settings → Security marks the
earlier sign-ins of a device (the same name, signed in before the one in use: a phone that was
reinstalled, or signed out and in) and removes them together, and removing a device offers its
earlier sign-ins with it. Each removal is still a rotation (§3.5 of the plan): a sign-in that
holds the keys might be a lost phone, and the server can't tell a wiped install from a stolen
one.

Replacing the account's keys wraps the new root key to each device the server lists, less those being
removed, going by what each one's certificate says: a removed device listed under another ID is left
out, an agent token never gets the root key, and a certificate listed for another device stops it.

**Moving a page** between the workspace and a private or shared tree is done by a device: it
re-seals the page under the destination's key, and the server deletes the old log, which people
who are losing access could read.

### 6.4 Knowing whose key it is

See §5.4. Comparing safety codes is optional. Without it, a server that lies about a public key
when someone is invited could receive the wrap meant for them. With it, both the key they sign with
and the key others wrap to are known to be theirs.

### 6.5 One copy of the notes

An encrypted workspace exists sealed on the server and whole on its members' devices, and nowhere
else. Agents don't get a copy: they reach it through the server's `/mcp` with a token that
carries its key (§6.9), or through the desktop app's local MCP, which serves the app's own data.
(0.3.0 also had headless processes with their own synced copy; 0.3.1 removed them, signed out any
that were enrolled, and replaced the keys they held.)

### 6.6 Converting a workspace

An owner turns encryption on or off in Workspace settings. The server can't seal or open
anything, so the members' devices convert it: each converts the documents it has whole and may
edit, sending a sealed (or readable) snapshot that the server switches one document at a time.
Files are converted with their pages. Editing never stops. Turning it off sends readable
snapshots back, and the server's own at-rest encryption takes over.

**A file gets its key only where it really is.** A file is named by its hash, so someone who may write
in the workspace can name one they haven't got (on a private page, say) on a page of theirs. The device
that seals that page may well have the file, and its key there would give it to them. So before it
seals documents, a device asks the server which of the files they name were put there by someone who had
them (`POST …/encryption/files`; [how the server knows](../reference/security.md#on-the-server)), and
writes keys there only. The rest stay without one: the page is converted all the same, the file doesn't
open from it, and adding the file again puts that right. The server's word is enough for this: until the
page is sealed, the server has the files itself. A file has one key wherever a device seals it, which
opens that file and nothing else.

- An app before 0.14.1 would write the key wherever a file is named. The server doesn't let one turn
  encryption on, and tells it nothing of a conversion under way, so it leaves its part to other devices.
- A server before 0.14.1 can't say where files are. It also gives any file of the workspace to any member
  who names it, so keys beside those names give away nothing more, and a device converts as it used to.
- In a workspace that's encrypted already, a device goes by what it knows itself. A file that came in
  without a key (an import) gets one only in what this device wrote; and a published page's copy (§3)
  takes a file along only if its block has the file's own key.

**Turning it off takes proof.** If the server's word were enough, whoever runs it could have every
device send its notes readable. So the owner's device makes a proof with the workspace's key (§5.9),
and the server passes it on: in `GET …/encryption`, and in sync (`TurnedOff`) before it tells a device
that a document isn't sealed. A device goes along only once it has checked one with the key it holds.
Until then it sends nothing readable, applies nothing unsigned, and its workspace stays encrypted; if
the server insists, it stops syncing that workspace and says why. The people of a private or shared
tree check a proof made with the tree's key, which the device that converts the tree adds. The server
keeps the proofs, for devices that were away.

- An app before 0.14 makes no proof, so the server refuses to turn encryption off from one, and asks
  to update it. A server before 0.14 can't pass one on, so the app asks to update the server.
- Encryption turned off before 0.14 left no proof either. A device that still has the workspace as
  encrypted (one that was away, or a browser) can't tell that from a server that lies, so it stops
  syncing it and says so. Removing the workspace from that device and opening it again is the person's
  own word that it was turned off: with no copy and no key of it left, the device goes by the server.
- A proof shows that **someone with the key** wanted it. That it was an owner is the server's check, as
  for every role.
- The device that converts a document sends all of it, everyone's changes together. **Who wrote what**
  stays as it was recorded when each change was pushed, sealed and signed (§6.1). The server never saw
  the text, so, as for a sealed snapshot (§6.2), it takes a member who may edit at their word for the rest.
- **Files after it's off** are given to those who can read a page that has them, and the server never saw
  who had which. What shows it is the key each file had on the page, which the page's history keeps: the
  server takes a page's word for a file once sealing the file with that key (§5.8) gives the ID beside
  it, which nobody can write who hasn't had the file or its key. A file named without its own key
  doesn't open from that page until it's added again.
- **Turning it on**, a document is readable on the server until its turn. A device follows that only
  for documents the server already had readable, and for each only until it has seen it sealed; then
  never again without a proof. A page made meanwhile goes up sealed from the start. A device that
  didn't have the workspace yet waits until its own document is sealed.
- **Once it's off**, a device drops the workspace's keys and asks for each document again, readable. A
  sealed answer that was still on its way is left out: only what a device asks for sealed is taken
  sealed. The browser converts nothing, so it learns that it's over from the server's list of
  workspaces, and believes that only once it has checked the proof.
- **On again after off**: from then on the proof no longer counts. If the workspace became standard
  in between, it gets a new key, and a device that was away takes it if a proof made with its old key
  shows that one was given up.
- **Ask chats** the server kept move into each person's own document, all of them, by whichever of
  their apps is open; it looks again until none is left.

A workspace whose roles come partly from [groups at a sign-in provider](../self-hosting/groups.md)
converts like any other: its members stay members. From then on, a group adds nobody by itself
(§6.11). Converted back to standard, the people waiting for approval simply join.

### 6.7 Deleting an account

Deleting an account deletes its keys, the wraps made to it, its sign-ins, its agent tokens, and
the workspaces only it was in. It's refused while it's the last owner of a workspace others are
in. The workspaces it leaves rotate their keys, as when someone is removed, and so do pages
shared with it as a guest.

### 6.8 The server's AI, by choice

In an encrypted workspace, the device finds the blocks for search by meaning and Ask. The server's
AI reads pages when asked, so Ask works as in any workspace: the device sends only what that
request needs, and the server keeps nothing it read. An owner can turn that off for the workspace
(Settings → AI); then only a model on the device answers. A server with `[e2ee] server_ai = false`
never reads any.

**Whose choice counts**: an owner's choice is kept in the workspace document, sealed like the rest
of it, so every device goes by it as soon as it syncs, and the server saying otherwise changes
nothing: it can only restrict further. A choice made in an app from before the workspace kept it is
taken up by the first updated device of an owner that connects while the server still says it's off.
Until then, and for a workspace no owner chose for, devices go by what the server says.

**Meeting notes** made that way come back sealed to the person (purpose 5). The seal says who they're
for, not who made them, so a device writes a result only for a job it asked for itself, into the page
it asked about, once. The readable recording, transcript and notes a device sends for them
are deleted when the job ends, is stopped or is replaced, and a recording no job asks for goes within
about an hour. The owner's choice is looked at again before anything goes to a provider, and a failed
job keeps what kind of failure it was, not the provider's words.

### 6.9 Agent tokens that carry their key

An agent can use an encrypted workspace through the server's own `/mcp`, as it uses a standard
one, with a token a member's device made. There's still one copy of the notes, the sealed one on
the server: no mirror, and no readable copy, index, embedding or cache kept
anywhere.

**Making it** (Settings → Agents → Create token, on a device that holds the keys):

1. The device draws 32 random bytes, the token's secret. The token is `dra_` and the secret in
   base64url, shown once to the person and never sent to the server at this point.
2. From the secret it derives two key pairs with HKDF-SHA256, each under its own label
   (`drusite agent token signing v1`, `drusite agent token encryption v1`): an Ed25519 signing
   key and an X-Wing encryption key (`drusite-e2ee`'s `token.rs`).
3. It certifies the token's public keys with the account's signing key, as a device's (§5.3,
   with `agent` set), naming the token's ID as the device.
4. It signs which encrypted workspaces the token is for, with the same key (its scope, §5.3).
5. It wraps each chosen workspace's current key to the token's encryption key (purpose 6).
6. It sends the token's ID, the BLAKE3 hash of its text (how the server looks tokens up, as for
   every access token), the certificate, the scope and the wraps. The server checks the certificate
   and the scope against the account's current key, that the wraps are of each workspace's current
   epoch, and that the person holds it.

**On each request** the server looks the token up by its hash, as for any token, then derives the
token's private keys from the token presented, opens its newest wrap of the workspace's key, walks
the epoch chain back as far as the documents need, and opens only the entries the tool call
reads, checking each one's signature against its device's certificate as a device does. Edits are
sealed under the current epoch and signed with the token's own key, and the server's checks of a
push (§6.1) hold for them as for any device. Search opens and scans the pages in the request; no
index or embedding is made. The keys are wiped when the request ends, and the decrypted bytes are
dropped with it. If a key doesn't unwrap, the call fails: nothing falls back to anything readable.

- **What a dump gives**: the wraps, the public keys, the certificate and the token's hash. The
  hash is BLAKE3 of the token's text; the keys are HKDF of its raw secret under other labels, so
  neither gives the other, and nothing on the server opens a wrap without the token.
- **What it reaches**: the workspaces chosen, and in them only what every member can (the
  workspace's own key, never a private or shared tree's). Another workspace holds no wrap to it,
  so naming it in the token's access gets nothing.
- **What it may do** (read only or edit, journal, moving pages to the trash, publishing) is set
  when it's made and changed in Settings → Agents; the server reads it afresh on every call, and
  never allows more than the person's role.
- **Key changes**: the device that rotates a workspace's key (§6.3) also wraps the new key to
  every live token whose certificate it can check: against its person's pinned key, or for the
  device's own account, against any version it holds, earlier ones included (§6.10). And only if the
  scope signed with it names that workspace: the server's word that it does isn't enough. A token made
  before 0.14.1 has no scope, so it gets no new key: it works until a workspace's key is next replaced,
  and Settings → Agents says to rotate it. One left
  out (by an older app, or a device approved after the person's keys were replaced and before
  0.7.2) gets the current key later from a device that may share it, and reads the epochs in
  between through the chain. A token's certificate stays at the version it was made under:
  replacing the account's keys doesn't certify tokens again, because every device checks it
  against that version's key. Revoking a token, or its running out, deletes its wraps at once and
  makes the key due to rotate, without it.
- **Visibility**: members see each token that can read their workspace, and whose it is. Every
  change it makes is in What agents changed, with its summary sealed under the workspace's key
  (`drusite agent activity key v1`); the server can't undo one, so a member's device does. What the
  call changed is sealed the same way (`drusite agent effects key v1`, 0.14.1) while the request runs,
  bound to that call, and a device undoes only that. The server also lists it in the clear, for older
  apps; a device from 0.14.1 doesn't read that, and doesn't undo a call from before. It also checks that
  what's named was made within two minutes of the call by a writer other than itself, in case a server
  kept the key from an agent's request. An undo is an edit like any other, so history has what it took
  back.
  The server pages that list and filters it by agent, time and whether a change is undone, all of
  which it holds in the clear anyway. It can't search the sealed summaries: a member's device
  searches the ones it opens.
- **Publishing** a page uploads a readable copy of that page (§3), as publishing from a device
  does.
- **Logs**: the MCP library logs requests and results in full at debug level, so the server holds
  it at `warn` whatever the log level.

**The honest limit**: this trusts the running server for the length of each request. Whoever
controls the server while an agent uses it could capture the token as it arrives and read that
workspace, now and later; and whoever holds the token can read it, through the server. A database
or backup taken alone opens nothing. Keep a token to the workspaces an agent needs, and revoke or
rotate one you no longer trust.

**Rotating it** (Settings → Agents → Rotate, `POST /api/v1/agent-tokens/<id>/rotate`) gives the
same entry (its name, permissions, workspaces and expiry) a new secret. The device does what
making a token does: a new secret, new key pairs derived from it, a new certificate, and wraps of
the current key of each encrypted workspace the old token held a key of. In one transaction the
server checks those as for a new token, stores them under a new token ID, revokes the old token,
deletes its access token and wraps, and marks those workspaces' keys due to rotate, so the old
secret can't open anything written after. The old certificate stays, so the old token's signed
edits still verify.

### 6.10 A device that came after a rotation

Entries are signed by the device (or token) that made them, and each device's certificate is
signed by its account's key at the version it was certified under. Devices kept through a
rotation are certified again under the new version; a device signed out before it, and an agent
token, keep only their old certificate. A device that lived through the rotation holds the old
version and checks those. Before 0.7.2 a device approved or recovered afterwards held only the
current version: it never trusted those devices, dropped their entries, and every later change
that built on one of them waited for it forever.

- **Earlier keys** come from the server's record of the current version (§5.3), sealed under its
  root key, which the server doesn't have, so the server can't slip in keys of its own. A device
  takes an earlier version only if, as well, the signed key changes lead from it to the current
  key without a break: an unsigned step (a reset) cuts off every version before it. Signed steps
  alone wouldn't do: they're signed by the *old* key, so anyone can make keys for v1 and v2 and
  sign a chain from them that ends at the real v3.
- **Giving them**: every device that holds the keys syncs its account's keys when it comes online,
  and gives the earlier versions it holds if the server's record lacks some; the server then tells
  the account's other devices to look again. So an account whose keys were replaced before 0.7.2
  gets its record once any of its 0.7.2 devices that lived through the rotations is online, and a
  device approved after them catches up within seconds.
- **Key work after catching up**: a device that adopts a newer version subscribes to the workspace
  again, for the key work the server offered while it was behind (the rotation that follows a
  removal), so a workspace's key is replaced right away rather than at some later reconnect.
- **Held back, not dropped**: an entry a device can't open yet (no key for its epoch, or its
  device not trusted yet) or that doesn't check out is kept as it came and never applied. It's
  opened again whenever the device learns a key, a certificate, its earlier keys, or accepts
  someone's changed keys; what built on it applies with it. Certificates that didn't check out
  are kept too, and checked again then.
- **Fetched again once**: when a device learns its earlier keys, it subscribes to the open
  workspace's documents again from the start, once, for what an app before 0.7.2 dropped.
- **Approving after a rotation**: a request says the account's current version, and a device that
  hasn't caught up neither takes it up nor approves it, so another device can.

### 6.11 Groups at a sign-in provider

A workspace's owners can map a group at the server's sign-in provider to a role
([Roles from groups](../self-hosting/groups.md)). In an encrypted workspace that can't add anyone
by itself: members' devices wrap the key to whoever the server says is a member (§6.3), so a group
that could add members could have the key wrapped to an account made by whoever controls the
identity provider. So:

- **Additions wait for an owner.** Someone a mapping would add is put on a waiting list, outside
  the workspace: not a member, no access, and no key. An owner approves them, one by one or all of
  a group at once (Settings → Members → Groups); only then are they members, with the group as
  their source. Someone already a member gains the group as a source if it gives them no more than
  they have; a **raise** (a group mapped as owner, or a mapping's role raised) waits for approval
  the same way, since an owner can let others in.
- **The server enforces it.** Someone waiting isn't on the workspace's access list, so the server
  refuses any wrap made to them (`ShareKeys`), whoever sends it.
- **One pass for many.** Approving a group's waiting people (up to 1,000 at a time) makes them
  members in one transaction; the next member's device that may share gets them all in one
  `KeyWork` and wraps the key to each in one `ShareKeys`. (People who haven't set up encryption
  yet get theirs when they do, as with an invitation.)
- **Removals are automatic.** Someone who leaves the group, or whose group's mapping is removed,
  leaves the workspace when their groups are next applied (within seconds with
  [SCIM](../self-hosting/scim.md), else at their next read) if nothing else keeps them in, and the
  key is due to rotate, as when an owner removes someone.

What this defends against is the identity provider, or whoever controls it, adding people or
raising them. Two limits:

- **Owners who sign in through that provider.** Whoever controls it can sign in as them and approve
  anyone. Owners of a workspace that must hold against the provider sign in another way
  (a passkey).
- **A compromised server.** As with an invitation, a server that is itself compromised could
  still claim someone is a member (§2, §6.4), or that a private or shared page is shared with them.
  Comparing safety codes shows whose key a wrap goes to.

### 6.12 Pages shared with a group

A restricted page's tree can be shared with a group (directory or made in the workspace). The
server expands it to the group's people who are members of the workspace and puts each on the
tree's access list, so the tree's key is still wrapped person by person (§6.3) by a device that may
share it. A group share reaches only people who are already members, who were let in by an owner
(§6.11 for groups), so a group can't bring in anyone new. Someone who leaves the group (or whom
the group was the only way to the page) loses the tree, and its key is due to rotate: once for the
tree, however many leave at once.

## 7. What the browser can and can't promise

The browser is a device like any other, with keys in its OPFS store that are wiped on sign-out.
Against a curious operator or a stolen database or backup, it's as safe as the apps. Against an
operator who serves modified JavaScript, it isn't, and Settings → Security says so the first
time an encrypted workspace opens in a browser.

## 8. Limits

- **Withheld updates.** A server can hide one device's edits from another. A document whose
  updates never arrive shows that some changes haven't arrived, and devices check after a
  snapshot that the server still has what they pushed.
- **The first key is trusted.** A device that has nothing of a workspace, or of a private or shared
  page, takes the first key the server gives it for it, and the server's word on whether it's
  encrypted. (Then it's held to both, §6.1 and §6.6.) A server that lies then can read what that
  device writes there, though not what others sealed, which the device can't open either: a new
  device that doesn't show the pages you expect is a reason to stop. The same goes for a workspace you
  removed from the device and opened again, and after signing in as someone else.
- **A device opened with the recovery key takes its account's public keys from the server.** The words
  open the root key, but don't say which account they're for, and the server knows the recovery key's
  public half. A lying server could give the device an account of its own making, which opens none of
  your workspaces. Your own safety code (Settings → Security) is the same as on your other devices if
  the keys are. (Approving from another device proves it, §5.5.)
- **Keys from before someone started over.** Their safety code covers the keys since. What their
  devices signed before is checked with keys the server names, as their new device can't vouch for
  the old ones.
- **A change of mind.** If an owner turns encryption off and on again before it's done, a lying
  server that kept the proof can show it to a device that was away the whole time.
- **A backup restored from before a key was replaced**, whose next replacement is made by another
  device: the two new keys differ, and a device that has the first refuses the second (§6.1).
  Removing the workspace from that device and opening it again takes the server's.
- **Removed people keep what they had.** Rotation protects what's written after the removal.
  It can't reach into a copy they already have.
- **Viewers hold the history.** A viewer's device has the whole document, history included.
- **Metadata** (§3) is visible to the server, by design: it enforces access.
- **Earlier keys need a device that kept them.** A device approved after a rotation trusts what
  was certified under the earlier keys only once a device that held them has given them (§6.10).
  If none is left (every such device removed, and the account recovered with the recovery key),
  entries signed under those certificates stay held back.
- **Losing every device and the recovery key** loses your private pages and the encrypted
  workspaces only you are in, for good. Shared ones can be given back by their other members.

## 9. Test vectors and tests

- **Golden vectors**: `crates/drusite-e2ee/vectors/v1.txt`, made by
  `crates/drusite-e2ee/tests/vectors.rs` from a deterministic random source
  (`drusite-e2ee test vectors v1`), for every format above: wraps, the epoch chain, account keys,
  device certificates, key changes, earlier account keys, safety codes (both versions), approval
  codes and statements, agent tokens' scopes, sealed summaries and effects, recovery words, the proof
  that encryption was turned off, sealed entries, sealed files and padding. CI checks them natively on
  Linux, macOS and Windows and as wasm, so every platform agrees byte for byte. Run
  `cargo test -p drusite-e2ee`.
- **Properties** (`tests/props.rs`): seal then open round-trips; any changed byte, associated
  data, epoch or signer fails; padding round-trips; derived keys differ per document and epoch.
- **Fuzz targets** (`crates/drusite-e2ee/fuzz`): every parser (sealed entry, file, identity,
  recovery words, wraps). They need nightly Rust and `cargo-fuzz`, and haven't been run for long
  yet.
- **A lying server**: `crates/drusite-core/src/sync/hostile.rs` tells a device everything §6.1, §6.3
  and §6.6 say it doesn't fall for, and checks that nothing readable leaves it.
- **End to end**: `crates/drusite-server/tests/e2ee.rs` runs real devices against a real server
  and PostgreSQL: setup, approval, sync, rotation, private pages and guests, and conversion; a
  snapshot whose replaced log is gone, which is kept, and a document that lost its base, healed by
  a device (`a_snapshot_whose_log_is_gone_…`); and an agent token on an encrypted workspace
  (`an_agent_token_uses_…`), through reading, search, edits, the trash, permissions, a key
  rotation, rotating the token and revocation, which checks that
  a dump of the database, the object store and logs at every level hold none of it.
