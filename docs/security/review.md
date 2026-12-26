# For the independent review

What to look at, in order, and the questions already known. The design is
[`e2ee.md`](e2ee.md); the reasons for each choice are in [`../phase11.md`](../phase11.md).

## Scope

1. **`crates/drusite-e2ee`** (formats, no I/O): every layout, label and length check; that every
   ciphertext's associated data binds it to where it belongs; the epoch chain; the approval
   code's commitment and the statement that ends an approval; an agent token's scope; the earlier versions' keys sealed by the root key; the proof that encryption
   was turned off (`proof.rs`); padding. About 2,600 lines, with golden vectors
   (`vectors/v1.txt`), property tests and fuzz targets.
2. **The devices' use of it** in `crates/drusite-core/src/e2ee.rs`: trust on first use and key
   changes (`pin`), which container keys it takes from the server (`take_container`), which
   documents may be readable (`Readable`, the one place that decides), what a device accepts from the
   server in `KeyWork`, rotation and catching up after one (§6.10), approving devices, making and
   rotating agent tokens and wrapping keys to them (`make_agent_token`, `token_wraps`),
   and opening entries (`sync/`).
3. **The server's checks** in `crates/drusite-server/src/sync/sealed.rs`, `sync/keywork.rs` and
   `e2ee.rs`: what it refuses without keys, and that no route hands one person's wraps to
   another.
4. **Agent tokens that carry their key** (§6.9): `drusite-e2ee`'s `token.rs` (the derivations
   and sealed summaries), and the server's `agent_tokens.rs`, the one place the server opens an
   encrypted workspace, with a token's keys, for one request.
5. **Groups** (§6.11, §6.12): the server's `groups.rs`, whose waiting list and approvals keep
   anyone a group would add or raise off an encrypted workspace's access list until an owner
   approves, and `share_groups.rs`, which gives a page shared with a group only to existing
   members and rotates the tree's key when someone loses it.

## Known questions

- **Snapshots are trusted as written by a member who may edit.** A snapshot declares no peers
  (it carries everyone's changes), so a member with the key could hide forged changes from other
  people's peers in one. Is a per-peer check on snapshots worth its cost?
- **Key substitution without safety codes.** On first use a device trusts the key the server
  hands it. Is the "safety code changed" flow, and the UI around it, enough for people who never
  compare codes?
- **First use of a container's key.** A device that has none takes the first the server gives it
  (§8). Should whoever makes or rotates a key sign it? That needs a new wrap format.
- **A device opened with the recovery key** learns its account's public keys from the server alone
  (§8). A proof made with the recovery key when it's made would close that, for keys made from then on.
  Is it worth telling apart from the old ones?
- **Starting over** (`reset`) makes keys not signed by the old ones, by design. Members must
  accept the change before sharing. Check nothing shares with an unaccepted key.
- **The browser** runs code the server serves. That's stated as out of scope; is the warning
  enough?
- **Dependencies**: `hpke`, `x-wing`, `ml-kem` and the crates they need are `cargo vet`
  exemptions, not audits.
- **Fuzzing**: the targets (`crates/drusite-e2ee/fuzz`) compile, but haven't had long runs.

## Running things

```bash
cargo test -p drusite-e2ee
cargo +nightly fuzz run entry -- -max_total_time=600   # from crates/drusite-e2ee
DRUSITE_TEST_DATABASE_URL=postgres://… cargo test -p drusite-server --test e2ee
```
