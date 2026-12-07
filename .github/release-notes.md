## 1.6.2

**A device approved after your keys were replaced reads everything again.** Nothing was lost: every
change was on the server all along. The device just wouldn't open some of them.

- **Fixed: a new device missed recent changes in encrypted workspaces.** After **Remove** in
  Settings → Security replaced your keys, a device approved afterwards didn't trust anything
  certified under the earlier keys: a phone you'd signed out of, or an agent token. It set their
  changes aside for good, and every later change that built on one of them waited behind it, so
  pages and edits from the days before were missing on that device. Now each version of your keys
  carries the earlier ones, sealed so only your devices can open them, and a device approved later
  checks the old certificates as the devices that lived through the change do. Changes it can't
  open yet are kept, not dropped, and open by themselves once it can.
- **Your devices keep up with your keys without opening Security.** A device used to take keys
  replaced elsewhere only while Settings → Security was open. Now it does each time it comes online.
- **Fixed: approving from a device that hadn't caught up failed** with a certificate error (it
  signed with keys the server no longer took). It catches up first, and one that can't doesn't take
  the request, so another device can.
- **Earlier sign-ins of a device, removed at once.** A phone you reinstalled, or signed out of and
  back into, left its old sign-in under the same name in Security, and removing each one replaced
  every key again. Security now marks them as **an earlier sign-in**, shows the time each signed in,
  and removes them together with one key replacement. It still replaces your keys: the server can't
  tell a wiped phone from a lost one.

- **Fixed: typing your recovery key quickly could leave a word marked wrong** ("pe isn't a recovery
  key word") after it was finished, and **Open** stayed greyed out.

**Upgrading.** Update the server first, then every device. A device that was approved after your
keys were replaced catches up by itself once it has 1.6.2 and one of your devices that held the
earlier keys (one that was there before you removed anything, such as your computer) has come online
with 1.6.2: no reinstall, no new approval. Signing out and in again isn't needed, and would only
mean approving it again.
