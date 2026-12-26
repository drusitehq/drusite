// SPDX-License-Identifier: AGPL-3.0-or-later

//! The Core API: the commands the UI sends, the responses it gets back, and the events the core
//! pushes to it.
//!
//! This is the UI's only way into the core. Each platform carries it its own way (Tauri's IPC
//! in `drusite-app`, direct calls in `drusite-wasm`), and the UI never knows which. The
//! TypeScript types are generated from these definitions (`cargo xtask bindings`), so the two
//! sides can't drift.
//!
//! Positions are UTF-16 code units within one block's text, as in the browser.

use drusite_model::database::{PropertyDef, Schema, Value, View};
pub use drusite_model::search::SnippetPart;
use drusite_model::{
    Block, BlockId, BlockKind, Day, Hue, Mark, PageId, PageKind, PageQuery, Property,
    PropertyValue, TextDir,
};
use serde::{Deserialize, Serialize};
use specta::Type;

/// Something the UI asks the core to do.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Command {
    /// The page tree. Answered with [`Response::Pages`].
    ListPages,
    /// Answered with [`Response::PageCreated`]. The new page shows in the sidebar under
    /// `parent`; nothing is added to `parent`'s text (see [`crate::children`]).
    CreatePage {
        parent: Option<PageId>,
        title: String,
        /// Kept for older callers; a page never gets a line of its own.
        #[serde(default)]
        placed: bool,
    },
    RenamePage {
        page: PageId,
        title: String,
    },
    /// Moves a page to position `index` among `parent`'s children (or the top-level pages).
    MovePage {
        page: PageId,
        parent: Option<PageId>,
        index: u32,
    },
    /// Moves a page, with its subpages, to the trash. Answered with [`Response::Done`].
    DeletePage {
        page: PageId,
    },
    /// What's in the trash. Answered with [`Response::Trash`].
    Trash,
    /// Puts a page back from the trash where it was (at the top level if the page it was under
    /// is still in the trash).
    RestorePage {
        page: PageId,
    },
    /// Deletes a page in the trash, and its subpages, for good. Refused for a page that isn't
    /// in the trash.
    DeleteForever {
        page: PageId,
    },
    /// Deletes everything in the trash for good.
    EmptyTrash,
    /// Makes the Welcome page, if the open workspace is a new install's first and has never had
    /// one (see [`crate::welcome`]); otherwise does nothing. The app asks once it starts.
    /// Answered with [`Response::Pages`].
    Welcome,
    /// Keeps a file on this device, to put on a page; it goes to the server when the device
    /// syncs. `data` is the file, in base64. Answered with [`Response::Attachment`], whose kind
    /// is the block to insert.
    AddAttachment {
        name: String,
        mime: String,
        data: String,
    },
    /// A file a page's attachment block names. Answered with [`Response::AttachmentData`], or
    /// [`ErrorCode::NotHere`] while it's being fetched from the server; then
    /// [`Event::AttachmentArrived`] says when it's here.
    ReadAttachment {
        blob: String,
    },
    /// A picture a page shows, in a format every screen can show: a HEIC or HEIF one (a Mac's
    /// screenshot, an iPhone's photo) as a JPEG made from it, at most 4096 pixels on a side;
    /// any other as it is. The file itself doesn't change. Answered with
    /// [`Response::Picture`], or as [`Command::ReadAttachment`] while it's being fetched.
    ReadPicture {
        blob: String,
    },
    /// The Markdown bridge: its folder and how its last round went. Answered with
    /// [`Response::Bridge`]; [`ErrorCode::Unsupported`] where there is no bridge (phones, the
    /// browser).
    BridgeStatus,
    /// Turns the Markdown bridge on with `folder` (a full path) or off. Answered with
    /// [`Response::Bridge`] once the first round has run. A folder that holds another
    /// workspace's pages is refused ([`ErrorCode::OtherWorkspace`]) unless `force`.
    SetBridgeFolder {
        folder: Option<String>,
        #[serde(default)]
        force: bool,
    },
    /// Imports a folder of Markdown notes (an Obsidian vault, say) as new pages under a new
    /// top-level page; the folder isn't changed. Answered with [`Response::Imported`]; desktops
    /// only.
    ImportFolder {
        folder: String,
    },
    /// One call to the server's API, signed as this device: `path` is under `api/v1/`, and
    /// `ws/…` is the open workspace's. `body` is JSON. Answered with [`Response::Api`] (the
    /// server's JSON), or [`ErrorCode::Account`] with the server's words. Not in a core
    /// without a server connection (the adapter answers it).
    Api {
        method: String,
        path: String,
        body: Option<String>,
    },
    /// End-to-end encryption (Phase 11): what this device holds, without asking the server.
    /// Answered with [`Response::E2ee`].
    E2eeLocal,
    /// Makes the account's first encryption keys, held by this device. `user` and `device` are
    /// from `GET api/v1/account/keys`. Answered with [`Response::E2eeSetUp`]: the body for
    /// `POST api/v1/account/keys`, and the recovery key's words, shown once.
    E2eeSetUp {
        user: String,
        device: String,
        /// Starting over: the server's current key version, to make new keys at the next one
        /// (everything lost, recovery key included).
        #[serde(default)]
        reset_from: Option<u32>,
    },
    /// Brings this device up to date with the server's record of its keys (the JSON of
    /// `GET api/v1/account/keys?since=0`: earlier versions' keys are taken only through signed
    /// steps from the first). Answered with [`Response::E2ee`].
    E2eeSync {
        keys: String,
    },
    /// The earlier versions' keys this device holds that the server's record (`keys`, as for
    /// [`Command::E2eeSync`]) lacks, sealed for the current version. Answered with
    /// [`Response::E2eeUpload`]: a body for `POST api/v1/account/keys/earlier`, or none.
    E2eeEarlierKeys {
        keys: String,
    },
    /// This device asks for the keys. Answered with [`Response::E2eeBody`]: the body for
    /// `POST api/v1/account/approvals`.
    E2eeRequestApproval,
    /// The waiting device's code, once another device answered (`approval` is the server's JSON
    /// of the request; `account_signing` is from `GET api/v1/account/keys`). Answered with
    /// [`Response::E2eeCode`], whose body is for `…/approvals/{id}/reveal`.
    E2eeReveal {
        approval: String,
        account_signing: String,
    },
    /// The person says the approving device shows `code`, the waiting device's, too. Until then
    /// this device takes no keys. Answered with [`Response::Done`].
    E2eeConfirmCode {
        code: String,
    },
    /// An approving device takes up a request. Answered with [`Response::E2eeBody`]: the body
    /// for `…/approvals/{id}/answer`.
    E2eeAnswer {
        approval: String,
    },
    /// The approving device's code, once the new device revealed its own. Answered with
    /// [`Response::E2eeCode`] (no body).
    E2eeApproverCode {
        approval: String,
    },
    /// The approving device's yes, after the person compared the codes. Answered with
    /// [`Response::E2eeBody`]: the body for `…/approvals/{id}/approve`.
    E2eeApprove {
        approval: String,
    },
    /// Opens the keys with the recovery key's words. Answered with [`Response::E2eeBody`]: the
    /// body for `POST api/v1/account/devices/keys`.
    E2eeRecover {
        words: SecretText,
        keys: String,
    },
    /// This device's registration again, after a recovery whose upload failed. Answered with
    /// [`Response::E2eeBody`].
    E2eeRegister,
    /// A new recovery key. Answered with [`Response::E2eeSetUp`]: the body for
    /// `POST api/v1/account/keys/recovery`, and the new words.
    E2eeNewRecoveryKey,
    /// New account keys held by every device in `keys` except those in `remove` (device IDs).
    /// Answered with [`Response::E2eeBody`]: the body for `POST api/v1/account/keys`.
    E2eeRotate {
        keys: String,
        remove: Vec<String>,
    },
    /// Forgets every key this device holds. Answered with [`Response::Done`].
    E2eeForget,
    /// Makes an agent token for the server's MCP endpoint (docs/security/e2ee.md §6.9): for
    /// the end-to-end encrypted workspaces among `workspaces`, it carries their key. Answered
    /// with [`Response::AgentTokenMade`]: the token, shown once, and the body for
    /// `POST api/v1/agent-tokens` (the UI adds the name and what it may do).
    MakeAgentToken {
        workspaces: Vec<String>,
    },
    /// What agents did through the server, as `GET ws/agent-activity` lists it (its JSON), with
    /// the summaries of an encrypted workspace's calls opened here. Answered with
    /// [`Response::ServerAgentCalls`].
    OpenServerAgentCalls {
        items: String,
    },
    /// Undoes an agent's call through the server in an end-to-end encrypted workspace, here
    /// (the server can't): `id` and `sealed_effects` are the call's, as the server lists it.
    /// Refused unless they were sealed with the workspace's key for that call.
    /// The undo syncs like any edit. Answered with [`Response::Done`]; then the UI tells the
    /// server (`POST ws/agent-activity/<id>/undone`).
    UndoSealedAgentCall {
        id: String,
        sealed_effects: Option<String>,
    },
    /// Moves a page in an end-to-end encrypted workspace (Private, Shared, or back to the
    /// workspace), done by this device since the server can't. Answered with
    /// [`Response::E2eeBody`]: the body for `ws/pages/<page>/move-sealed`. Nothing changes here
    /// until the move comes back through sync.
    E2eeMovePage {
        page: PageId,
        to: crate::trees::MoveTarget,
        /// For `shared`: what every member may do (`editor` or `viewer`).
        everyone: Option<String>,
    },
    /// Everyone whose account keys this device knows, with safety codes. Answered with
    /// [`Response::E2eePeople`].
    E2eePeople,
    /// Accepts someone's changed keys, and marks their safety code verified or not. Answered
    /// with [`Response::Done`].
    E2eeTrust {
        user: String,
        verified: bool,
        /// The code the person was shown. Refused if it isn't theirs any more: their keys changed
        /// since.
        code: String,
    },
    /// Whether a word is on the recovery key's list. Answered with [`Response::E2eeWord`].
    E2eeCheckWord {
        word: String,
    },
    /// A page was looked at (in the foreground for a few seconds): noted for analytics, at most
    /// once per page per 30 minutes, until the server has it. Answered with [`Response::Done`].
    RecordView {
        page: PageId,
    },
    /// The views not sent to the server yet. Answered with [`Response::Views`].
    PendingViews,
    /// The server has these views (their `id`s).
    ViewsSent {
        ids: Vec<u32>,
    },
    /// The workspaces on this device and in the account. Answered with
    /// [`Response::Workspaces`].
    ListWorkspaces,
    /// Makes a new workspace on this device and opens it. Answered with
    /// [`Response::Workspaces`].
    CreateWorkspace {
        name: String,
        icon: String,
        /// End-to-end encrypted (docs/phase11.md §2): only its members' devices can read it.
        /// Needs this device to hold the account's keys (Settings → Security).
        #[serde(default)]
        encrypted: bool,
    },
    /// Lets the server's AI read the open end-to-end encrypted workspace's pages when asked, or
    /// stops it (owners; docs/phase11.md §6). Through the server; answered with
    /// [`Response::Workspaces`].
    SetServerAi {
        enabled: bool,
    },
    /// Turns end-to-end encryption on for the open workspace (owners; docs/phase11.md §8), or
    /// off. Every device then converts its part in the background; `GET ws/encryption` says
    /// where it's up to. Through the server; answered with [`Response::Done`].
    SetEncryption {
        on: bool,
    },
    /// Opens another workspace: [`Event::WorkspaceChanged`] follows, at once for one on this
    /// device, once it arrives for one only on the server.
    SwitchWorkspace {
        workspace: drusite_model::WorkspaceId,
    },
    /// Renames the open workspace or changes its icon (`None` leaves it).
    UpdateWorkspace {
        name: Option<String>,
        icon: Option<String>,
    },
    /// Deletes this device's copy of a workspace (not the open one); it stays on the server.
    /// Refused while it has unsynced changes, unless `force`.
    RemoveWorkspace {
        workspace: drusite_model::WorkspaceId,
        force: bool,
    },
    /// A page's versions, newest first, grouped by `window` seconds (0: every change). They come
    /// in parts, as there can be very many. Answered with [`Response::History`], which says
    /// whether there are earlier ones.
    PageHistory {
        page: PageId,
        window: u32,
        /// The versions before this one (the last one's ID of the part before); the newest without.
        #[serde(default)]
        #[specta(optional)]
        before: Option<String>,
        /// How many at most: 50 unless given, and never more than 200. It can be fewer, also when
        /// there are earlier ones.
        #[serde(default)]
        #[specta(optional)]
        limit: Option<u32>,
        /// Only those with a name, however old.
        #[serde(default)]
        #[specta(optional)]
        only_named: bool,
    },
    /// Version `version` of a page as it looked, with what changed since `compare` (another
    /// version's ID) highlighted, or else since the version before it in the list grouped by
    /// `window`; nothing is highlighted without either. Answered with [`Response::Version`].
    PageVersion {
        page: PageId,
        version: String,
        compare: Option<String>,
        #[serde(default)]
        #[specta(optional)]
        window: Option<u32>,
    },
    /// Puts a page back to how it was at `version`, as a new edit that history keeps.
    RestoreVersion {
        page: PageId,
        version: String,
    },
    /// Names a version of a page, or takes its name away (`None`).
    NameVersion {
        page: PageId,
        version: String,
        name: Option<String>,
    },
    /// Loads a page for editing. Answered with [`Response::Opened`]. Each open is matched by a
    /// [`Command::ClosePage`]; the page stays open until every view that opened it has closed it.
    OpenPage {
        page: PageId,
    },
    ClosePage {
        page: PageId,
    },
    /// Applies edits to an open page, in order, and saves them. Answered with
    /// [`Response::Edited`].
    Edit {
        page: PageId,
        edits: Vec<Edit>,
    },
    /// Makes a canvas under `parent`. Answered with [`Response::PageCreated`]. To show it inside
    /// its parent as a canvas, insert a [`BlockKind::Canvas`] block there and pass `placed`.
    CreateCanvas {
        parent: Option<PageId>,
        title: String,
        /// Kept for older callers; a canvas never gets a line of its own.
        #[serde(default)]
        placed: bool,
    },
    /// Changes an open canvas's shapes, in order, as one change, and saves them. Answered with
    /// [`Response::Edited`], whose patch lists the shapes as they are now.
    EditCanvas {
        page: PageId,
        edits: Vec<drusite_model::canvas::ShapeEdit>,
    },
    /// Asks GitHub whether a newer Drusite is out, on the stable channel or (with
    /// `prereleases`) the pre-release one too. Answered with [`Response::UpdateCheck`]. Only the
    /// apps answer it (the adapter, as for AI calls); the web app updates with its server.
    CheckForUpdates {
        prereleases: bool,
    },
    /// Downloads `version` (the one a check offered), checks its signature, installs it and
    /// restarts the app. [`Event::UpdateProgress`] says how the download goes. Desktops only.
    InstallUpdate {
        version: String,
        prereleases: bool,
    },
    /// Opens one of Drusite's release pages or files (`https://github.com/<repo>/…`) in the
    /// system's browser. Anything else is refused. Answered with [`Response::Done`].
    OpenReleaseLink {
        url: String,
    },
    /// Opens a link from a page (`http`, `https` or `mailto`; see [`crate::links`]) in the
    /// system's browser or mail app, when the person clicks it. Anything else is refused.
    /// Answered with [`Response::Done`]. Only the apps answer it; the web app opens a new tab.
    OpenWebLink {
        url: String,
    },
    /// The UI has loaded and is showing what it opened. Benchmarks wait for this.
    Ready,
    /// How this device stands with its server: signed in or not, and how sync is going.
    AccountStatus,
    /// Signs in to the Drusite server at `server` (its address, as the person typed it), in the
    /// system browser. Answers at once; how it goes arrives as [`Event::AccountChanged`].
    /// Only the apps can sign in; elsewhere this is [`ErrorCode::Unsupported`].
    SignIn {
        server: String,
    },
    /// Gives up a sign-in still waiting in the browser.
    CancelSignIn,
    /// Signs this device out of its server. Its notes stay on the device.
    SignOut {
        /// In a browser, where signing out deletes its copy of the notes: even if some haven't
        /// reached the server. Refused without it ([`ErrorCode::Invalid`]). An app keeps its
        /// notes either way.
        #[serde(default)]
        force: bool,
    },
    /// Sets a page's icon (an emoji, or an image added with [`Command::AddAttachment`]), or takes
    /// it away. Answered with [`Response::Done`].
    SetPageIcon {
        page: PageId,
        icon: Option<drusite_model::PageIcon>,
    },
    /// The workspace's icon library, in name order. Answered with [`Response::WorkspaceIcons`].
    WorkspaceIcons,
    /// Saves a picture (added with [`Command::AddAttachment`], or a page's uploaded icon) to the
    /// workspace's icon library as `name`, for every page and callout of the workspace. The name
    /// is tidied (lowercase, spaces as `_`) and must be new to the library. Answered with
    /// [`Response::WorkspaceIcons`].
    AddWorkspaceIcon {
        name: String,
        file: drusite_model::PageFile,
    },
    /// Renames an icon of the library. Answered with [`Response::WorkspaceIcons`].
    RenameWorkspaceIcon {
        id: String,
        name: String,
    },
    /// Takes an icon out of the library. Pages and callouts that use it keep showing it.
    /// Answered with [`Response::WorkspaceIcons`].
    RemoveWorkspaceIcon {
        id: String,
    },
    /// Sets a page's cover, moves it (a new position), or takes it away. Answered with
    /// [`Response::Done`].
    SetPageCover {
        page: PageId,
        cover: Option<drusite_model::PageCover>,
    },
    /// Sets a page's description; empty takes it away. Answered with [`Response::Done`].
    SetPageDescription {
        page: PageId,
        description: String,
    },
    /// Marks a page as a template ("Use as template"), or takes the mark away. Only a page or a
    /// database's row can be one: not a database, a canvas, the journal or a journal entry.
    /// Taking the mark off the journal's template leaves the journal without one. Answered with
    /// [`Response::Done`].
    SetPageTemplate {
        page: PageId,
        template: bool,
    },
    /// Locks a page against changes ("Lock page", "Lock database", "Lock canvas"), or unlocks
    /// it. A guard against accidents, not a permission: anyone who can edit it can unlock it.
    /// Answered with [`Response::Done`].
    SetPageLocked {
        page: PageId,
        locked: bool,
    },
    /// Sets "Expand in sidebar" for a page and everything inside it: whether opening a page
    /// inside it opens its row in the sidebar. The pages inside lose their own choices and take
    /// this one. Answered with [`Response::Done`].
    SetPageExpand {
        page: PageId,
        expand: bool,
    },
    /// Puts a tag on a page, or takes it off. A tag is its name, whatever its case: one that no
    /// page has yet is made by this, and one that no page has any more is gone. Answered with
    /// [`Response::Done`].
    SetPageTag {
        page: PageId,
        tag: String,
        on: bool,
    },
    /// Renames a tag on every page that has it and this person can edit. To the name of another
    /// tag, the two become that one. Answered with [`Response::Done`].
    RenameTag {
        tag: String,
        name: String,
    },
    /// Gives a tag a colour, in place of the one that comes from its name. Answered with
    /// [`Response::Done`].
    SetTagColor {
        tag: String,
        color: drusite_model::database::Color,
    },
    /// Takes a tag off every page that has it and this person can edit; the pages stay. Answered
    /// with [`Response::Done`].
    RemoveTag {
        tag: String,
    },
    /// Sets a page's property, or removes it (`value` none).
    SetProperty {
        page: PageId,
        name: String,
        value: Option<PropertyValue>,
    },
    /// Gives a page's property another name, with its value and what it can choose from. Refused
    /// when the page has one of that name. Answered with [`Response::Done`].
    RenameProperty {
        page: PageId,
        name: String,
        to: String,
    },
    /// The properties pages have of their own, by name, with the options there are to choose
    /// from on `page`. Answered with [`Response::PageProperties`].
    PageProperties {
        page: Option<PageId>,
    },
    /// Makes the options of the property called `name` exactly these, for every page that has it
    /// and this person can edit. A new one has no ID yet (`""`) and gets one. Answered with
    /// [`Response::PropertyOptions`].
    SetPropertyOptions {
        page: PageId,
        name: String,
        options: Vec<drusite_model::database::SelectOption>,
    },
    /// The journal entry for `date` (the person's own day, as their device has it), made from
    /// the template if there isn't one yet. Answered with [`Response::JournalDay`].
    OpenJournalDay {
        date: Day,
    },
    /// The journal entry for `date` if there is one, or else how a new one would start: its
    /// title and the template's blocks, filled in for the day. Nothing is stored, so browsing
    /// days leaves no empty entries; the UI makes the entry ([`Command::OpenJournalDay`]) on
    /// the first change. Answered with [`Response::JournalPeek`].
    PeekJournalDay {
        date: Day,
    },
    /// Makes one of two journal entries for the same day. What both have is there once, what only
    /// `from` has goes into `into` where it was, with its subpages and the values `into` doesn't
    /// have, and a line they answered differently has both answers, as one of
    /// [`Command::PageClashes`]. `from` goes to the trash. Answered with [`Response::Done`].
    JoinJournalEntries {
        into: PageId,
        from: PageId,
    },
    /// Two pages side by side, line by line. Answered with [`Response::Comparison`].
    CompareEntries {
        left: PageId,
        right: PageId,
    },
    /// The lines of a page that two devices answered differently, and nobody has chosen between.
    /// Answered with [`Response::Clashes`].
    PageClashes {
        page: PageId,
    },
    /// Keeps one of a clash's answers (its ID), or all of them (`None`). Answered with
    /// [`Response::ClashSettled`].
    SettleClash {
        page: PageId,
        clash: String,
        keep: Option<String>,
    },
    /// Takes back a [`Command::SettleClash`], with what it was answered with.
    UnsettleClash {
        page: PageId,
        undo: String,
    },
    /// The first blocks of a page, for a preview of it (hovering a link to it). Answered with
    /// [`Response::PagePeek`].
    PeekPage {
        page: PageId,
        /// For a link to one block of the page: the preview starts at that block (from the
        /// top if it isn't there any more).
        #[serde(default)]
        #[specta(optional)]
        from: Option<BlockId>,
    },
    /// The pages that link to a page: by a link or a mention in their text, or by showing it as
    /// a block. Answered with [`Response::Backlinks`].
    Backlinks {
        page: PageId,
    },
    /// Turns a block of an open page into a subpage (Notion's "Turn into page"): the new page,
    /// under `page`, is titled with the block's text and holds the blocks nested under it, and
    /// the block becomes a link to it. Answered with [`Response::PageCreated`].
    TurnIntoPage {
        page: PageId,
        block: BlockId,
    },
    /// The pages a query matches. Answered with [`Response::Pages`].
    QueryPages {
        query: PageQuery,
    },
    /// The settings that sync with the account. Answered with [`Response::Settings`].
    Settings,
    /// Changes one setting. Answered with [`Response::Settings`].
    SetSetting {
        setting: Setting,
    },
    /// Full-text search of this device's pages: every word must match, the last as a prefix.
    /// With `tags`, only pages that have all of them; without words too, all those pages, the
    /// newest first. Answered with [`Response::SearchResults`], best first, one hit per page.
    Search {
        query: String,
        #[serde(default)]
        tags: Vec<String>,
        limit: u32,
    },
    /// Agents: the local MCP endpoint and the tokens made for agents on this computer. Answered
    /// with [`Response::Agents`].
    Agents,
    /// What agents changed (here and, on the apps, on the server), a page at a time, newest
    /// first, filtered. Answered with [`Response::AgentActivity`].
    AgentActivity {
        query: AgentActivityQuery,
    },
    /// Turns the local MCP endpoint (`http://127.0.0.1:<port>/mcp`) on or off. Desktops only.
    SetLocalAgents {
        enabled: bool,
        port: u16,
    },
    /// Makes a token for an agent on this computer. Answered with [`Response::AgentToken`]:
    /// the only time the token is shown.
    CreateAgentToken {
        name: String,
        access: AgentAccess,
    },
    /// Disconnects an agent on this computer.
    RevokeAgentToken {
        id: String,
    },
    /// Takes back what one agent call changed, as a new edit.
    UndoAgentCall {
        id: String,
        source: AgentSource,
    },
    /// The AI providers on this device and what each feature uses. Answered with
    /// [`Response::Ai`].
    Ai,
    /// Adds a provider (`id` none) or changes one. A `None` key keeps the one already saved; an
    /// empty one removes it. Answered with [`Response::AiProviderSaved`].
    SaveAiProvider {
        id: Option<String>,
        kind: AiKind,
        name: String,
        base_url: Option<String>,
        api_key: Option<String>,
    },
    /// Removes a provider; the features that used it are left without one.
    DeleteAiProvider {
        id: String,
    },
    /// Picks the provider and model a feature uses, or none.
    SetAiFeature {
        feature: AiFeature,
        choice: Option<AiChoice>,
    },
    /// The models a provider offers. Answered with [`Response::AiModels`].
    AiModels {
        provider: String,
    },
    /// *Test connection*: lists the models, then tries each model given with a tiny request.
    /// Answered with [`Response::AiCheck`].
    TestAiProvider {
        provider: String,
        chat_model: Option<String>,
        embedding_model: Option<String>,
    },
    /// Which of a device provider's models show in Ask, and models added by hand.
    SetAiModels {
        provider: String,
        models: Vec<AiModel>,
    },
    /// The AI on the server: its own providers, this account's, and the account's choices.
    /// Answered with [`Response::AccountAi`].
    AccountAi,
    /// Adds a provider to the account (`id` none) or changes one; its key is kept on the
    /// server. A `None` key keeps the one already saved; an empty one removes it. Answered with
    /// [`Response::AccountAiProviderSaved`].
    SaveAccountAiProvider {
        id: Option<String>,
        kind: AiKind,
        name: String,
        base_url: Option<String>,
        api_key: Option<String>,
    },
    DeleteAccountAiProvider {
        id: String,
    },
    /// What a server or account provider lists now. Answered with [`Response::AiModels`].
    AccountAiModels {
        provider: String,
    },
    /// Which of an account provider's models show in Ask, and models added by hand.
    SetAccountAiModels {
        provider: String,
        models: Vec<AiModel>,
    },
    /// *Test connection* for a server or account provider, run by the server. Answered with
    /// [`Response::AiCheck`].
    TestAccountAiProvider {
        provider: String,
        chat_model: Option<String>,
        embedding_model: Option<String>,
    },
    /// The model a feature starts with, as `place:provider/model`, synced with the account.
    SetAiChoice {
        feature: AiTask,
        model: Option<String>,
    },
    /// A new meeting: a row of the meetings database (made on first use) titled `title`, dated
    /// `at`, with Summary, Notes and Transcript tabs. Answered with [`Response::MeetingStarted`].
    StartMeeting {
        title: String,
        at: drusite_model::database::DateTime,
    },
    /// The meeting notes for a calendar event: the meetings database's row made for it before,
    /// or a new one (as [`Command::StartMeeting`] makes one) with the event's title, Date,
    /// Attendees and Event. Answered with [`Response::MeetingStarted`].
    OpenEventNote {
        event: CalendarEvent,
    },
    /// Adds a meeting's recording (base64) to the top of its Transcript tab, as an attachment.
    /// Answered with [`Response::Attachment`].
    AttachMeetingAudio {
        page: PageId,
        name: String,
        mime: String,
        data: String,
    },
    /// Adds a meeting's recording from a file on this device (one the app's recorder wrote), as
    /// [`Command::AttachMeetingAudio`] does from base64. Answered with [`Response::Attachment`].
    /// The apps only take files from their recordings folder, and delete them once kept.
    AttachMeetingRecording {
        page: PageId,
        path: String,
        name: String,
        mime: String,
    },
    /// What a meeting is doing, in its row's Status: "Recording", "Uploading 40%", ….
    SetMeetingStatus {
        page: PageId,
        status: Option<String>,
    },
    /// Transcribes a meeting's recording with this model (as `place:provider/model`): on the
    /// server for server and account models, here for a device's. Its transcript goes under the
    /// recording in the Transcript tab. With `summaries`, it's summarised after (as apps before
    /// 0.7.4 did); without, the person asks for a summary with [`Command::SummarizeMeeting`].
    /// Answered with [`Response::Done`] once started; progress shows in the row's Status.
    TranscribeMeeting {
        page: PageId,
        blob: String,
        name: String,
        mime: String,
        transcription: String,
        #[serde(default)]
        summaries: Option<String>,
        language: Option<String>,
    },
    /// Writes a meeting's summary, from its transcript and notes, with this chat model, in place
    /// of the Summary tab's: on the server, or here for a device's model. Answered with
    /// [`Response::Done`] once started; progress shows in the row's Status.
    SummarizeMeeting {
        page: PageId,
        summaries: String,
    },
    /// Stops transcribing a meeting.
    StopMeeting {
        page: PageId,
    },
    /// Whether Ask your notes works with this device's server, and with what. Answered with
    /// [`Response::AskStatus`].
    AskStatus,
    /// The saved conversations, most recent first. Answered with [`Response::Conversations`].
    Conversations,
    /// One conversation, with its messages. Answered with [`Response::Conversation`].
    Conversation {
        id: String,
    },
    RenameConversation {
        id: String,
        title: String,
    },
    DeleteConversation {
        id: String,
    },
    /// Asks the notes a question (continuing `conversation`, or starting one). Answered with
    /// [`Response::Done`] at once; the answer arrives as [`Event::Ask`]s naming `request`, which
    /// the UI picks.
    Ask {
        request: String,
        conversation: Option<String>,
        question: String,
        /// The local date, `YYYY-MM-DD`, so "yesterday" means the asker's.
        today: Option<String>,
        /// Keeps the answer to this page and the pages inside it (asked from that page). Only
        /// where [`AskStatus::page_scope`] says the server can.
        #[serde(default)]
        page: Option<PageId>,
        /// The model to answer with, as `place:provider/model`; the chat's, or the default,
        /// when none.
        #[serde(default)]
        model: Option<String>,
    },
    /// Stops following an answer. The server still finishes and saves it.
    CancelAsk {
        request: String,
    },
    /// How a page is shared to the web, as the server says (and whether this person may change
    /// it). Answered with [`Response::Share`]; when the server can't be asked, with what the
    /// workspace last heard and `available` false.
    Share {
        page: PageId,
    },
    /// How a page is shared, from the workspace document alone (no server needed). Answered
    /// with [`Response::Share`].
    LocalShare {
        page: PageId,
    },
    /// Publishes a page to the web, or changes how. Answered with [`Response::Share`].
    Publish {
        page: PageId,
        change: ShareChange,
    },
    /// Takes a page off the web at once. Answered with [`Response::Share`].
    Unpublish {
        page: PageId,
    },
    /// Gives a published page a new link; the old one stops working. Answered with
    /// [`Response::Share`].
    RegenerateShareLink {
        page: PageId,
    },
    /// Makes a database under `parent` (inside it, shown as a block, when `inline`). Answered
    /// with [`Response::DatabaseCreated`]. An inline database's block goes at the end of
    /// `parent`'s text, unless `placed` (the caller puts it there itself). A full-page database
    /// gets no line, as for [`Command::CreatePage`].
    CreateDatabase {
        parent: Option<PageId>,
        title: String,
        inline: bool,
        template: crate::database::Template,
        #[serde(default)]
        placed: bool,
    },
    /// A database's schema and views. Answered with [`Response::Database`].
    Database {
        database: PageId,
    },
    /// What a view shows (the first view when `view` is none). Answered with
    /// [`Response::View`].
    QueryView {
        database: PageId,
        view: Option<String>,
        clock: crate::database::Clock,
        /// A filter and sorts shown in place of the view's own, for this query only (a locked
        /// database, filtered on one screen): the view as saved is left as it is.
        #[serde(default)]
        adjust: Option<ViewAdjust>,
    },
    /// A row's cells, for its page; none when the page isn't a row. Answered with
    /// [`Response::RowCells`].
    RowCells {
        row: PageId,
        clock: crate::database::Clock,
    },
    /// Adds or changes a property. A new relation with `twin_name` is two-way: the related
    /// database gets a property of that name showing the other side. Answered with
    /// [`Response::Database`].
    PutProperty {
        database: PageId,
        property: PropertyDef,
        twin_name: Option<String>,
    },
    /// Removes a property (and a two-way relation's other side). Answered with
    /// [`Response::Database`].
    DeleteProperty {
        database: PageId,
        property: String,
    },
    /// Adds or changes a view. Answered with [`Response::Database`].
    PutView {
        database: PageId,
        view: View,
    },
    DeleteView {
        database: PageId,
        view: String,
    },
    /// Sets a cell, or clears it (`value` none). The title cell renames the row; the far side
    /// of a two-way relation changes the rows on the other end.
    SetCell {
        row: PageId,
        property: String,
        value: Option<Value>,
    },
    /// Adds a row (after `after`, or last) with these values. Answered with
    /// [`Response::PageCreated`].
    CreateRow {
        database: PageId,
        title: String,
        values: Vec<CellValue>,
        after: Option<PageId>,
    },
    /// A copy of a database's row, placed after it: its values (an ID gets the next number), its
    /// icon and cover, and its page's content, titled "… (copy)". Answered with
    /// [`Response::PageCreated`]. A journal entry can't be copied: there's one a day.
    DuplicateRow {
        row: PageId,
    },
    /// Whether a formula reads and type-checks, against a database's properties. Answered with
    /// [`Response::FormulaCheck`].
    CheckFormula {
        database: PageId,
        expression: String,
    },
    /// Imports a Notion export (its `.zip`, or the folder it unzips to), offline, as new pages
    /// under a new top-level page. Answered with [`Response::NotionImported`]; desktops.
    ImportNotion {
        path: String,
    },
    /// The open workspace as a zip in Notion's Markdown & CSV layout, made on this device, so
    /// encrypted workspaces export too. Answered with [`Response::Exported`].
    ExportWorkspace,
    /// The same, from the export's bytes (base64), for phones and the browser.
    ImportNotionData {
        name: String,
        data: String,
    },
    /// Imports straight from Notion's API, with an internal integration's token: every page
    /// shared with the integration. A token given is kept in the device's key store for next
    /// time; none uses the one kept. Answered with [`Response::NotionImported`] at the end,
    /// with [`Event::NotionProgress`] on the way.
    ImportNotionApi {
        token: Option<String>,
    },
    /// Whether a Notion token is kept. Answered with [`Response::NotionToken`].
    NotionToken,
    /// Forgets the kept Notion token.
    ForgetNotionToken,
}

/// How a page is shared to the web.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ShareInfo {
    pub published: bool,
    /// The public link, while it's published.
    pub url: Option<String>,
    pub include_subpages: bool,
    pub allow_indexing: bool,
    /// When the link stops working, in Unix milliseconds.
    #[specta(type = Option<u32>)]
    pub expires_at: Option<i64>,
    pub expired: bool,
    pub has_password: bool,
    /// Whether this person may change it.
    pub can_publish: bool,
    /// Whether this came from the server now. When false, it's what the workspace last heard,
    /// and `message` says why the server couldn't be asked.
    pub available: bool,
    pub message: Option<String>,
}

/// A change to how a page is shared. Fields left out stay as they are (off, for a new link).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ShareChange {
    pub include_subpages: Option<bool>,
    pub allow_indexing: Option<bool>,
    pub expiry: Option<ExpiryChange>,
    pub password: Option<PasswordChange>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ExpiryChange {
    /// Unix milliseconds, in the future.
    Set {
        #[specta(type = u32)]
        at: i64,
    },
    Clear,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum PasswordChange {
    Set { password: String },
    Clear,
}

/// What [`Command::QueryView`] shows in place of the view's own filter and sorts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ViewAdjust {
    pub filter: Option<drusite_model::database::Filter>,
    pub sorts: Vec<drusite_model::database::ViewSort>,
}

/// One value for [`Command::CreateRow`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct CellValue {
    pub property: String,
    pub value: Value,
}

/// Whether Ask your notes works, as the server says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AskStatus {
    pub signed_in: bool,
    pub available: bool,
    /// Why not, in words: no server, no chat model on it, search off.
    pub message: Option<String>,
    /// `not_signed_in`, `unreachable`, `disabled`, `search_off`, `no_chat_model`, `old_server`.
    pub reason: Option<String>,
    /// The name of the model a new chat starts with.
    pub model: Option<String>,
    /// That model, as `place:provider/model`. Older servers leave it out.
    pub model_ref: Option<String>,
    /// Whether meaning is searched too (the server has an embedding model).
    pub semantic: bool,
    /// The server's embedding model, when it has one.
    pub embedding_model: Option<String>,
    /// Documents waiting to be indexed.
    pub indexing: u32,
    /// Whether a question can be kept to one page and the pages inside it; older servers can't.
    pub page_scope: bool,
}

/// A saved conversation, as listed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ConversationSummary {
    pub id: String,
    pub title: String,
    /// Unix milliseconds.
    #[specta(type = u32)]
    pub updated_at: i64,
}

/// A block an answer cites as `[n]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AskSource {
    pub n: u32,
    pub page: PageId,
    pub block: Option<BlockId>,
    pub title: String,
    /// The page is gone, or Ask may no longer read it.
    pub missing: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum AskRole {
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AskMessage {
    pub id: String,
    pub role: AskRole,
    pub text: String,
    /// The sources it cites (answers only).
    pub sources: Vec<AskSource>,
    pub model: Option<String>,
    /// The model, as `place:provider/model` (answers only; older servers leave it out).
    pub model_ref: Option<String>,
    /// Why the answer stopped short, if it did.
    pub error: Option<String>,
    /// Unix milliseconds.
    #[specta(type = u32)]
    pub at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct Conversation {
    pub id: String,
    pub title: String,
    /// The model it was last answered with, as `place:provider/model`.
    pub model: Option<String>,
    pub messages: Vec<AskMessage>,
}

/// A step in an answer as it streams in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum AskUpdate {
    /// The question is saved, in this conversation.
    Started {
        conversation: String,
        title: String,
        message: String,
        /// What answers it, as `place:provider/model`, and its name.
        model: Option<String>,
        model_name: Option<String>,
    },
    /// The model asked for can't answer, and which one does instead, in a sentence.
    Notice { text: String },
    /// The blocks the answer may cite, by number.
    Sources { sources: Vec<AskSource> },
    /// More of the answer.
    Text { text: String },
    /// The answer is complete and saved; `cited` are the numbers it cited.
    Done {
        message: Option<String>,
        cited: Vec<u32>,
        model: Option<String>,
        model_ref: Option<String>,
    },
    /// It stopped; what came before is saved.
    Failed { message: String },
}

/// Which API an AI provider speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum AiKind {
    Anthropic,
    OpenAi,
    Google,
    Mistral,
    OpenRouter,
    /// Any server speaking the OpenAI-compatible API: LiteLLM, Ollama, vLLM, LM Studio, …
    OpenAiCompatible,
}

/// What the UI needs to know about a kind of provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AiKindInfo {
    pub kind: AiKind,
    pub label: String,
    /// The vendor's address; none for a custom endpoint, which must be given one.
    pub default_base_url: Option<String>,
    pub needs_key: bool,
    /// Whether it makes embeddings (Anthropic doesn't).
    pub embeds: bool,
}

/// Something AI does, each with its own provider and model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum AiFeature {
    Chat,
    Embeddings,
}

impl AiFeature {
    pub const ALL: [Self; 2] = [Self::Chat, Self::Embeddings];

    pub fn name(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Embeddings => "embeddings",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AiChoice {
    pub provider: String,
    pub model: String,
}

/// A provider set up on this device. Its key is never sent back, only whether there is one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AiProvider {
    pub id: String,
    pub kind: AiKind,
    pub name: String,
    pub base_url: Option<String>,
    /// The key's last four characters, when there is one.
    pub key_hint: Option<String>,
    /// The models it shows in Ask, and models added by hand.
    pub models: Vec<AiModel>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AiFeatureChoice {
    pub feature: AiFeature,
    pub choice: Option<AiChoice>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AiModel {
    pub id: String,
    pub name: Option<String>,
    /// Whether it looks like an embedding model.
    #[serde(default)]
    pub embeddings: bool,
    /// What it's for, as the provider says or its name suggests; people can change it.
    #[serde(default = "AiUse::chat")]
    pub used_for: AiUse,
    /// Added by hand rather than listed by the provider.
    #[serde(default)]
    pub manual: bool,
}

/// What a model is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum AiUse {
    Chat,
    Embeddings,
    Transcription,
    /// Images, speech, moderation: listed, not offered for anything.
    Other,
}

impl AiUse {
    pub const fn chat() -> Self {
        Self::Chat
    }
}

/// A feature that starts with a model of the account's choosing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum AiTask {
    Chat,
    Summaries,
    Transcription,
}

impl AiTask {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Summaries => "summaries",
            Self::Transcription => "transcription",
        }
    }
}

/// A provider in the server's config, for everyone signed in to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ServerAiProvider {
    pub id: String,
    pub name: String,
    pub kind: AiKind,
    pub models: Vec<AiModel>,
}

/// The model each feature starts with, as `place:provider/model`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AiChoices {
    pub chat: Option<String>,
    pub summaries: Option<String>,
    pub transcription: Option<String>,
}

/// The AI on the server, as this account sees it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AccountAi {
    pub signed_in: bool,
    /// Why the server's AI couldn't be read, if it couldn't.
    pub message: Option<String>,
    pub server: Vec<ServerAiProvider>,
    /// The account's own providers, keys kept on the server.
    pub account: Vec<AiProvider>,
    /// Whether the server lets people add providers to their account, and private addresses.
    pub accounts_enabled: bool,
    pub accounts_private: bool,
    pub choices: AiChoices,
    pub server_defaults: AiChoices,
}

/// One step of *Test connection*.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AiCheckStep {
    pub what: String,
    pub ok: bool,
    pub detail: String,
    pub millis: u32,
}

/// What an agent may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AgentAccess {
    /// It may add to and edit pages, not only read them.
    pub write: bool,
    /// It may edit journal entries too.
    pub journal: bool,
}

/// Where an agent call happened.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum AgentSource {
    /// Through this computer's local MCP endpoint.
    Device,
    /// Through the server's.
    Server,
}

/// An agent connected to this computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AgentToken {
    pub id: String,
    pub name: String,
    pub access: AgentAccess,
    /// Unix milliseconds.
    #[specta(type = u32)]
    pub created_at: i64,
    #[specta(type = Option<u32>)]
    pub last_used_at: Option<i64>,
}

/// One agent call that changed something.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AgentCall {
    pub id: String,
    pub source: AgentSource,
    /// The agent's name.
    pub agent: String,
    pub tool: String,
    /// What it did, in a sentence: "Added 2 blocks to “Groceries”".
    pub summary: String,
    /// Unix milliseconds.
    #[specta(type = u32)]
    pub at: i64,
    #[specta(type = Option<u32>)]
    pub undone_at: Option<i64>,
    /// The pages it touched.
    pub pages: Vec<PageId>,
}

/// Which agent calls [`Command::AgentActivity`] lists: every one, or those a search and filters
/// leave, one page after another.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AgentActivityQuery {
    /// Words each call's summary holds (its page's title is in it), case ignored.
    #[serde(default)]
    pub search: Option<String>,
    /// One agent's calls, by its name.
    #[serde(default)]
    pub agent: Option<String>,
    /// From this time on (unix milliseconds).
    #[serde(default)]
    #[specta(type = Option<u32>)]
    pub since: Option<i64>,
    /// Before this time (unix milliseconds).
    #[serde(default)]
    #[specta(type = Option<u32>)]
    pub until: Option<i64>,
    /// Only undone calls (true), or only those that can still be undone (false).
    #[serde(default)]
    pub undone: Option<bool>,
    /// The page after this call (the last one shown); the first page if left out.
    #[serde(default)]
    pub after: Option<AgentCursor>,
    /// How many calls to a page: 25 if left out, at most 100.
    #[serde(default)]
    pub limit: Option<u32>,
}

/// Where a page of agent calls ends: its last call's time and ID. Calls are listed by time, then
/// by ID, newest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AgentCursor {
    /// Unix milliseconds.
    #[specta(type = u32)]
    pub at: i64,
    pub id: String,
}

/// The local MCP endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct LocalAgents {
    /// This build can run one (desktops).
    pub available: bool,
    pub enabled: bool,
    pub port: u16,
    /// Where agents connect: `http://127.0.0.1:<port>/mcp`.
    pub url: String,
    /// Why it isn't running, when it should be.
    pub problem: Option<String>,
}

/// The port the local MCP endpoint uses unless the person picks another.
pub const LOCAL_AGENTS_PORT: u16 = 47_321;

/// A page that matched a search, at the block that matched best (none when only the title did).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SearchHit {
    pub page: PageId,
    pub title: String,
    pub block: Option<BlockId>,
    pub snippet: Vec<SnippetPart>,
}

/// The Markdown bridge on this device.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct BridgeStatus {
    /// The folder pages are written to; none while the bridge is off.
    pub folder: Option<String>,
    /// How the last round went, if one has run since the app started.
    pub last: Option<BridgeRound>,
}

/// What one round of the Markdown bridge did.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct BridgeRound {
    /// Files whose edits came back into their pages.
    pub merged: u32,
    /// Pages made for new files.
    pub created: u32,
    /// Pages moved to the trash because their files were deleted.
    pub trashed: u32,
    /// Files written.
    pub written: u32,
    /// Files it couldn't read or write.
    pub problems: Vec<String>,
    /// Why the round failed, if it did.
    pub error: Option<String>,
}

/// A line of a page that two devices answered differently: "Energy: 4" and "Energy: 3".
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct Clash {
    pub id: String,
    /// The block it's in, or the first one.
    pub block: BlockId,
    /// The heading it's under.
    pub under: Option<String>,
    /// Two or more, in the page's order.
    pub answers: Vec<ClashAnswer>,
}

/// A [`Clash`] that has been settled, here or on another device: the answer that counts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SettledClash {
    pub id: String,
    pub keep: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ClashAnswer {
    pub id: String,
    pub kind: BlockKind,
    /// The line with this answer; what the others don't have is `ins`.
    pub spans: Vec<crate::history::DiffSpan>,
    pub author: Option<crate::history::Author>,
    /// When it was written, in Unix seconds; 0 when that isn't known.
    #[specta(type = u32)]
    pub at: f64,
}

/// A line of two pages side by side: on both, or on one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ComparedLine {
    pub left: Option<crate::history::VersionBlock>,
    pub right: Option<crate::history::VersionBlock>,
}

/// A page in [`Event::PagesKept`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct KeptPage {
    pub id: PageId,
    pub title: String,
}

/// A page in the trash.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TrashItem {
    pub id: PageId,
    pub title: String,
    /// The page it goes back under when restored.
    pub parent: Option<PageId>,
    /// When it went in the trash, in Unix milliseconds. (A plain number for TypeScript: these
    /// are never NaN, which is what would make specta's `f64` nullable.)
    #[specta(type = u32)]
    pub trashed_at: f64,
    /// When it will be deleted for good, in Unix milliseconds.
    #[specta(type = u32)]
    pub deleted_at: f64,
    /// How many pages went with it.
    pub subpages: u32,
}

/// The settings that live in the workspace, so they sync with the account and a new device has
/// them after signing in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    /// The page new journal entries go under. Made on first use.
    pub journal_parent: Option<PageId>,
    /// The page new journal entries are copied from: its blocks, with `{{date}}`,
    /// `{{title}}` and `{{weekday}}` filled in.
    pub journal_template: Option<PageId>,
    /// The first day of the week in calendars: 0 is Sunday, 1 Monday.
    pub week_start: u8,
    /// Whether Ask your notes may read journal entries. Off unless switched on.
    pub ask_journal: bool,
    /// The database meetings are rows of. Made with the first meeting.
    pub meetings_parent: Option<PageId>,
    /// Extra instructions for meeting summaries ("Use British spelling").
    pub meeting_instructions: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            journal_parent: None,
            journal_template: None,
            week_start: 1,
            ask_journal: false,
            meetings_parent: None,
            meeting_instructions: None,
        }
    }
}

/// One setting's new value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "type", content = "value", rename_all = "camelCase")]
pub enum Setting {
    JournalParent(Option<PageId>),
    JournalTemplate(Option<PageId>),
    WeekStart(u8),
    AskJournal(bool),
    MeetingInstructions(Option<String>),
}

/// One change to a page, as the editor makes it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Edit {
    InsertText {
        block: BlockId,
        pos: u32,
        text: String,
    },
    DeleteText {
        block: BlockId,
        pos: u32,
        len: u32,
    },
    Format {
        block: BlockId,
        start: u32,
        end: u32,
        mark: Mark,
        on: bool,
    },
    /// Enter: the text after `pos` moves to a new block of kind `kind`.
    Split {
        block: BlockId,
        pos: u32,
        kind: BlockKind,
    },
    /// A new empty block after `after`, or at the top.
    InsertBlock {
        after: Option<BlockId>,
        kind: BlockKind,
    },
    /// Backspace at the start of a block: join it onto the block before it.
    Join {
        block: BlockId,
    },
    DeleteBlock {
        block: BlockId,
    },
    SetKind {
        block: BlockId,
        kind: BlockKind,
    },
    SetIndent {
        block: BlockId,
        indent: u8,
    },
    /// Moves a block to just after `after`, or to the top.
    MoveBlock {
        block: BlockId,
        after: Option<BlockId>,
    },
    /// Colours a block's text, or (with none) takes its colour away.
    SetColor {
        block: BlockId,
        color: Option<Hue>,
    },
    /// Colours a block's background, or (with none) takes its colour away.
    SetBackground {
        block: BlockId,
        background: Option<Hue>,
    },
    /// Sets which way a block's text runs, or (with none) leaves it to the text.
    SetDirection {
        block: BlockId,
        dir: Option<TextDir>,
    },
}

/// The core's answer to a [`Command`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Response {
    Pages {
        pages: Vec<PageInfo>,
    },
    PageCreated {
        page: PageInfo,
    },
    Opened {
        view: PageView,
    },
    Edited {
        outcome: EditOutcome,
    },
    Account {
        status: AccountStatus,
    },
    /// The journal entry for a day; `created` when it was made just now.
    JournalDay {
        page: PageInfo,
        created: bool,
    },
    /// A day's entry (`page`), or, when it has none yet, the entry it would start as (`draft`).
    JournalPeek {
        page: Option<PageInfo>,
        draft: Option<JournalDraft>,
    },
    Comparison {
        rows: Vec<ComparedLine>,
    },
    Clashes {
        clashes: Vec<Clash>,
        /// The ones an answer was chosen for.
        settled: Vec<SettledClash>,
    },
    /// A clash was settled: `undo` takes it back ([`Command::UnsettleClash`]).
    ClashSettled {
        undo: String,
    },
    /// A page's first blocks, with mentions in their text as the pages' titles.
    PagePeek {
        blocks: Vec<Block>,
    },
    /// The pages linking to a page, in page-tree order.
    Backlinks {
        links: Vec<Backlink>,
    },
    Settings {
        settings: Settings,
    },
    WorkspaceIcons {
        icons: Vec<drusite_model::WorkspaceIcon>,
    },
    SearchResults {
        hits: Vec<SearchHit>,
    },
    Trash {
        pages: Vec<TrashItem>,
    },
    History {
        history: crate::history::History,
    },
    Workspaces {
        workspaces: Vec<crate::workspaces::WorkspaceInfo>,
    },
    Views {
        views: Vec<PendingView>,
    },
    /// What this device holds of the account's encryption keys.
    E2ee {
        status: E2eeStatus,
        /// This person's safety code, once this device holds the keys.
        safety_code: Option<String>,
    },
    /// New keys or a new recovery key: the body to send, and the recovery key's words.
    E2eeSetUp {
        body: String,
        words: SecretText,
    },
    /// A body to send to the server, as JSON text.
    E2eeBody {
        body: String,
    },
    /// A body to send to the server if there's anything to send.
    E2eeUpload {
        body: Option<String>,
    },
    /// An agent token just made: the token, shown once, and the body to send with the name and
    /// permissions added.
    AgentTokenMade {
        token: SecretText,
        body: String,
    },
    ServerAgentCalls {
        activity: Vec<AgentCall>,
    },
    /// The six-digit code to show, and (for the waiting device) the body to send.
    E2eeCode {
        code: String,
        body: Option<String>,
    },
    E2eeWord {
        known: bool,
    },
    E2eePeople {
        people: Vec<KeyedPerson>,
    },
    /// The server's answer to [`Command::Api`], as JSON text.
    Api {
        body: String,
    },
    Version {
        version: crate::history::VersionView,
    },
    Attachment {
        kind: BlockKind,
    },
    /// A file, in base64.
    AttachmentData {
        data: String,
    },
    /// A picture, in base64: `mime` is its type when it was made into another (`image/jpeg`),
    /// absent when it's the file as it is.
    Picture {
        data: String,
        mime: Option<String>,
    },
    Bridge {
        status: BridgeStatus,
    },
    Imported {
        report: crate::import::ImportReport,
    },
    Agents {
        local: LocalAgents,
        tokens: Vec<AgentToken>,
    },
    AgentActivity {
        /// One page, newest first.
        calls: Vec<AgentCall>,
        /// Set when there are more: the next page is after this call.
        next: Option<AgentCursor>,
        /// The agents that changed anything, by name, for the agent filter.
        agents: Vec<String>,
        /// Why the server's calls couldn't be listed, if they couldn't.
        server_problem: Option<String>,
    },
    AgentToken {
        token: String,
        url: String,
    },
    Ai {
        /// Whether this build can reach AI providers.
        available: bool,
        kinds: Vec<AiKindInfo>,
        providers: Vec<AiProvider>,
        features: Vec<AiFeatureChoice>,
    },
    AiProviderSaved {
        provider: AiProvider,
    },
    AccountAi {
        ai: AccountAi,
    },
    MeetingStarted {
        page: PageInfo,
    },
    AccountAiProviderSaved {
        provider: AiProvider,
        /// The saved key was removed because the address changed.
        key_dropped: bool,
    },
    AiModels {
        models: Vec<AiModel>,
    },
    AskStatus {
        status: AskStatus,
    },
    Conversations {
        conversations: Vec<ConversationSummary>,
    },
    Conversation {
        conversation: Conversation,
    },
    AiCheck {
        steps: Vec<AiCheckStep>,
    },
    Share {
        share: ShareInfo,
    },
    DatabaseCreated {
        page: PageInfo,
        schema: Schema,
    },
    Database {
        schema: Schema,
    },
    View {
        result: crate::database::ViewResult,
    },
    RowCells {
        schema: Option<Schema>,
        row: Option<crate::database::RowView>,
    },
    FormulaCheck {
        check: crate::database::FormulaCheck,
    },
    NotionImported {
        report: crate::database::notion::NotionReport,
    },
    /// A workspace's export: its file name and the zip's bytes (base64).
    Exported {
        name: String,
        data: String,
        report: crate::export::ExportReport,
    },
    NotionToken {
        saved: bool,
    },
    UpdateCheck {
        check: crate::release::UpdateCheck,
    },
    Done,
    /// The properties pages have of their own, in name order.
    PageProperties {
        properties: Vec<PageProperty>,
    },
    /// A page's property's options, as they are now.
    PropertyOptions {
        options: Vec<drusite_model::database::SelectOption>,
    },
}

/// Something that happened in the core that the UI didn't ask for, or that other views of the
/// same data need to hear about.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Event {
    /// The page tree or a title changed.
    PagesChanged { pages: Vec<PageInfo> },
    /// What's in the trash changed.
    TrashChanged { pages: Vec<TrashItem> },
    /// These pages were deleted on another device while they were written in here, so they're back.
    PagesKept { pages: Vec<KeptPage> },
    /// The page's [`Command::PageClashes`] may be others now, because of another device.
    ClashesChanged { page: PageId },
    /// An agent on this computer changed something, or the agents' list changed.
    AgentsChanged,
    /// The AI providers or the features' choices changed.
    AiChanged,
    /// A file this device was waiting for has come from the server.
    AttachmentArrived { blob: String },
    /// The Markdown bridge ran a round that did something, or failed.
    BridgeChanged { status: BridgeStatus },
    /// An open page changed other than through the edits just answered (another device, or the
    /// part of a batch that was applied before one edit failed).
    PageChanged { page: PageId, patch: PagePatch },
    /// An open page had to be reloaded from its last saved state (after an internal error).
    /// The editor should replace what it shows with `view`.
    PageReloaded { view: PageView, reason: String },
    /// Another workspace is open now: everything the UI shows of the old one is gone.
    WorkspaceChanged {
        workspace: drusite_model::WorkspaceId,
    },
    /// The open workspace isn't this person's any more, so this device deleted its copy:
    /// `reason` is `removed` (someone removed them) or `deleted` (its owner deleted it).
    WorkspaceLost { name: String, reason: String },
    /// The list of workspaces changed (one made, renamed, removed, or the account's listed).
    WorkspacesChanged {
        workspaces: Vec<crate::workspaces::WorkspaceInfo>,
    },
    /// The account or sync status changed.
    AccountChanged { status: AccountStatus },
    /// The settings changed, here or on another device.
    SettingsChanged { settings: Settings },
    /// The workspace's icon library changed, here or on another device.
    WorkspaceIconsChanged {
        icons: Vec<drusite_model::WorkspaceIcon>,
    },
    /// More of an answer to [`Command::Ask`].
    Ask { request: String, update: AskUpdate },
    /// How an import from Notion's API is going.
    NotionProgress { done: u32, total: u32, what: String },
    /// How downloading an update is going: bytes so far, of `total` when it's known.
    UpdateProgress { downloaded: u32, total: Option<u32> },
}

/// A view waiting to go to the server.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PendingView {
    pub id: u32,
    pub page: PageId,
    /// Unix milliseconds. (A plain number for TypeScript: never NaN.)
    #[specta(type = u32)]
    pub at: f64,
}

/// A calendar event, as the app hands it to [`Command::OpenEventNote`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct CalendarEvent {
    /// The server's ID for it (its calendar's, and the occurrence's).
    pub id: String,
    pub title: String,
    /// In the person's own time zone, as the device shows it.
    pub start: drusite_model::database::DateTime,
    pub end: Option<drusite_model::database::DateTime>,
    /// Names, or addresses where there's no name.
    pub attendees: Vec<String>,
    /// The attendees with their names and emails, as the calendar gives them (apps from 0.7.4;
    /// `attendees` is read when this is empty).
    #[serde(default)]
    pub people: Vec<EventPerson>,
    /// A video call's address.
    pub meeting_url: Option<String>,
    /// The event in its calendar's app.
    #[serde(default)]
    pub link: Option<String>,
}

/// Someone invited to a calendar event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct EventPerson {
    pub name: Option<String>,
    pub email: Option<String>,
}

/// A page's place in the tree.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PageInfo {
    pub id: PageId,
    pub parent: Option<PageId>,
    pub title: String,
    pub children: Vec<PageId>,
    pub kind: PageKind,
    /// In name order.
    pub properties: Vec<Property>,
    /// Shared to the web, as the workspace last heard from the server.
    pub published: bool,
    /// Where it shows: for everyone in the workspace, private, or shared with some people.
    pub section: crate::trees::Section,
    /// Its icon, before its title wherever it's named.
    pub icon: Option<drusite_model::PageIcon>,
    /// Its cover, a banner above its title.
    pub cover: Option<drusite_model::PageCover>,
    /// A line or two under its title; empty for none.
    pub description: String,
    /// A journal entry's day, as Today and Journals find it: its Date. `None` for other pages,
    /// for an entry without one, and for a template in the journal's database (which isn't an
    /// entry). Read-only: change the day with [`Command::SetProperty`].
    pub day: Option<Day>,
    /// It's a template: new journal entries can start from it. Set with
    /// [`Command::SetPageTemplate`].
    pub template: bool,
    /// Locked against changes: the apps show it read-only and agents leave it alone. Set with
    /// [`Command::SetPageLocked`].
    pub locked: bool,
    /// Its own "Expand in sidebar" choice, if it made one; a page without one takes its
    /// parent's, and the default is on. Set with [`Command::SetPageExpand`].
    pub expand: Option<bool>,
    /// Its tags, in alphabetical order. Set with [`Command::SetPageTag`].
    pub tags: Vec<drusite_model::tag::Tag>,
}

/// A property pages have of their own. Its options are the same on every page that has it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PageProperty {
    pub name: String,
    /// What most of the pages that have it hold in it.
    pub kind: drusite_model::database::PropertyKind,
    pub options: Vec<drusite_model::database::SelectOption>,
    /// How many pages have it.
    pub pages: u32,
}

/// A page that links to another, and where.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct Backlink {
    pub page: PageId,
    /// The first block that links, if a block does.
    pub block: Option<BlockId>,
    /// That block's text, with mentions as the pages' titles, cut short; empty when a block
    /// shows the page rather than naming it in its text.
    pub text: String,
}

/// A journal entry that isn't stored yet: what [`Command::OpenJournalDay`] would make.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct JournalDraft {
    pub title: String,
    /// The template's icon and cover, which the entry gets too.
    pub icon: Option<drusite_model::PageIcon>,
    pub cover: Option<drusite_model::PageCover>,
    /// The template's tags, which the entry gets too.
    pub tags: Vec<drusite_model::tag::Tag>,
    /// The template's blocks, filled in for the day; one empty paragraph without a template.
    /// Their IDs are the draft's own: the entry made from it has the same blocks, in the same
    /// order, under new IDs.
    pub blocks: Vec<Block>,
}

/// An open page: everything the editor needs to show it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PageView {
    pub id: PageId,
    pub title: String,
    /// In display order.
    pub blocks: Vec<Block>,
    /// A canvas's shapes, by `z`; empty for other pages.
    pub shapes: Vec<drusite_model::canvas::Shape>,
}

/// What a batch of edits did.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct EditOutcome {
    /// The blocks the edits created (splits and inserted blocks), in the order they were made.
    pub created: Vec<BlockId>,
    pub patch: PagePatch,
}

/// The blocks that changed, and only those. Apply `removed`, then `upserted` in order: each
/// block goes right after its `after` block (or first, for `None`). When `order` is set, the
/// change can't be described block by block: show the blocks in that order.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PagePatch {
    pub upserted: Vec<PlacedBlock>,
    pub removed: Vec<BlockId>,
    pub order: Option<Vec<BlockId>>,
    /// On a canvas: shapes that are new or changed, as they are now.
    pub shapes: Vec<drusite_model::canvas::Shape>,
    /// On a canvas: shapes that are gone.
    pub shapes_removed: Vec<drusite_model::ShapeId>,
}

impl PagePatch {
    pub fn is_empty(&self) -> bool {
        self.upserted.is_empty()
            && self.removed.is_empty()
            && self.order.is_none()
            && self.shapes.is_empty()
            && self.shapes_removed.is_empty()
    }
}

/// A block and the block shown before it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PlacedBlock {
    pub block: Block,
    pub after: Option<BlockId>,
}

/// How this device stands with its server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AccountStatus {
    /// The server this device is signed in to (or signing in to), as its public URL.
    pub server: Option<String>,
    /// The account's email address, once known.
    pub email: Option<String>,
    pub phase: SyncPhase,
    /// What went wrong, in words for the person, when something did.
    pub message: Option<String>,
    /// The server's version, as it said when sync last connected. `None` until then, and from
    /// a server that doesn't say.
    pub server_version: Option<String>,
}

impl AccountStatus {
    pub fn signed_out(message: Option<String>) -> Self {
        Self {
            server: None,
            email: None,
            phase: SyncPhase::SignedOut,
            message,
            server_version: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum SyncPhase {
    /// Not signed in: the notes live on this device only.
    SignedOut,
    /// Waiting for the person to finish signing in, in the browser.
    SigningIn,
    /// Connecting to the server.
    Connecting,
    /// Connected; changes go both ways as they happen.
    Online,
    /// Can't reach the server; trying again. Changes wait on the device.
    Offline,
    /// Stopped by something a retry won't fix (see the message).
    Failed,
}

/// Why a command failed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, thiserror::Error)]
#[serde(rename_all = "camelCase")]
#[error("{message}")]
pub struct ApiError {
    pub code: ErrorCode,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ErrorCode {
    UnknownPage,
    UnknownBlock,
    /// A position past the end of a block, or inside a character.
    InvalidPosition,
    /// The command needs the page open first.
    PageNotOpen,
    /// A page can't move under itself.
    Cycle,
    /// The page was reloaded from its last saved state; the edit was not applied.
    Reloaded,
    /// Reading or writing the local store failed.
    Storage,
    /// This build can't do that (signing in, in the browser build).
    Unsupported,
    /// Signing in or out failed.
    Account,
    /// A value the command can't use (an empty property name, a template that isn't a page).
    Invalid,
    /// The file isn't on this device yet; it's being fetched.
    NotHere,
    /// The Markdown folder holds another workspace's pages.
    OtherWorkspace,
    /// A device asking to be approved showed its code to another device already: it asks again.
    OtherApprover,
    Internal,
}

/// Where this device stands with the account's encryption keys.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum E2eeStatus {
    /// Not compared with the server yet.
    Unknown,
    /// The account has no encryption keys yet.
    NotSetUp,
    /// The account has keys; this device needs approving, or the recovery key.
    NeedsDevice,
    /// This device asked for the keys and waits for another to approve it.
    Waiting,
    /// This device holds the keys, at this version.
    Ready { version: u32 },
    /// This device held keys that the account no longer gives it (it was removed).
    Removed,
    /// What this device holds doesn't follow from the server's keys: they were reset elsewhere,
    /// or aren't what they claim.
    Mismatch,
    /// The device was approved, but nothing the approving device signed says for which account:
    /// it (or the server) is older than 0.14.1, or the server isn't honest. No keys were taken, and
    /// the device asks again. Said once; then it's [`Self::NeedsDevice`].
    Unproven,
}

/// Someone whose account keys this device knows (docs/phase11.md §3.6), for safety codes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct KeyedPerson {
    pub user: String,
    /// Their safety code at the keys trusted (or, when `changed`, at the keys offered).
    pub safety_code: String,
    /// Their keys changed in a way this device couldn't follow: nothing is shared with them,
    /// and their devices' changes aren't applied, until this is accepted.
    pub changed: bool,
    /// Marked as verified by comparing safety codes.
    pub verified: bool,
}

/// Text that mustn't be logged, such as a recovery key's words: shown as `…` by `Debug`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct SecretText(pub String);

impl std::fmt::Debug for SecretText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SecretText(…)")
    }
}

impl Drop for SecretText {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.0);
    }
}

impl ApiError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl From<drusite_crdt::Error> for ApiError {
    fn from(err: drusite_crdt::Error) -> Self {
        use drusite_crdt::Error as E;
        let code = match &err {
            E::UnknownBlock(_) => ErrorCode::UnknownBlock,
            E::UnknownPage(_) => ErrorCode::UnknownPage,
            E::OutOfRange { .. } | E::InsideCharacter(_) => ErrorCode::InvalidPosition,
            E::Cycle => ErrorCode::Cycle,
            E::Poisoned => ErrorCode::Reloaded,
            E::Invalid(_) => ErrorCode::Invalid,
            _ => ErrorCode::Internal,
        };
        Self::new(code, err.to_string())
    }
}

impl From<crate::Error> for ApiError {
    fn from(err: crate::Error) -> Self {
        match err {
            crate::Error::Document(e) => e.into(),
            crate::Error::UnknownDoc(_) => Self::new(ErrorCode::UnknownPage, err.to_string()),
            other => Self::new(ErrorCode::Storage, other.to_string()),
        }
    }
}
