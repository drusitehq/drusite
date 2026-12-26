# Publishing pages

Anyone who can edit a page can publish it as a read-only web page that anyone with the link can
open, without an account.

**Share → Publish → Publish to web** makes the link. Then, each off until you turn it on:

- **Include subpages**: the pages inside are published too, as a small site. A private page, or one
  shared with some people only, isn't, even when it shows under the published page;
- **Search engines**: let search engines list it;
- **Link expires**: the link stops working after a day you pick;
- **Password**: readers need a password to open it.

The published page is live: readers always see it as it is now. **Unpublish** takes it down at
once, and **Make a new link** replaces the address, so the old one stops working. A link that doesn't
work looks the same as one that never existed.

What readers see is plain HTML, in light and dark, with no scripts; a table wider than the
reader's screen scrolls sideways. Columns, callout kinds, block colours and captions show as in the
app, and formulas are typeset as math (MathML), without a script either. Links to pages that aren't
published become plain text: a line linking to a page shows only when that page is published too, and a
mention of a page that isn't reads "Private page", so its title isn't given away. Your server may serve published pages from a host of their own,
such as `pages.example.com`, so the app itself can stay private.

Viewers and guests can't publish. A page that isn't for the whole workspace is published only by
people who can edit it, and only its own people see its link. An agent can publish only if you allowed it when you connected
it. In an [encrypted workspace](encryption.md), publishing puts a readable copy of the page on
your server, which the app says before it does; the copy is refreshed after edits while an
editor's device is online.

A published page's views are counted per day, as a number only.
