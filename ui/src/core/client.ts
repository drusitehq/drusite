// SPDX-License-Identifier: AGPL-3.0-or-later

// The UI's way into the core. Everything in the UI goes through `CoreClient`; how a command
// reaches the core (Tauri's IPC on desktop and mobile, a direct call into WebAssembly in the
// browser) is a `Transport`, chosen once at startup. Nothing else in the UI knows which.

import { clockAt, utcOffset } from "./time";
import type {
  AccountAi,
  AccountStatus,
  AgentAccess,
  AgentActivityQuery,
  AgentSource,
  AiCheckStep,
  AiChoice,
  AiFeature,
  AiKind,
  AiModel,
  AiProvider,
  AiTask,
  ApiError,
  AskStatus,
  Backlink,
  Block,
  BlockId,
  BlockKind,
  BridgeStatus,
  CalendarEvent,
  CellValue,
  Clash,
  Clock,
  Color,
  Command,
  ComparedLine,
  Conversation,
  ConversationSummary,
  Edit,
  EditOutcome,
  Event,
  FormulaCheck,
  History,
  ImportReport,
  JournalDraft,
  NotionReport,
  PageCover,
  PageFile,
  PageIcon,
  PageId,
  PageInfo,
  PageQuery,
  PageView,
  PendingView,
  PropertyDef,
  PropertyValue,
  SelectOption,
  PageProperty,
  Response,
  RowView,
  Schema,
  SearchHit,
  Setting,
  Settings,
  ShapeEdit,
  ShareChange,
  ShareInfo,
  Template,
  TrashItem,
  UpdateCheck,
  Value,
  VersionView,
  View,
  ViewAdjust,
  ViewResult,
  WorkspaceIcon,
  WorkspaceId,
  WorkspaceInfo,
} from "./types";

/** The person's clock, for formulas and "today" in filters: in the app's time zone (core/time). */
export function clock(): Clock {
  const now = Date.now();
  return { now: clockAt(now), utcOffset: utcOffset(now) };
}

export type * from "./types";

/** A recording that has started on the platform's recorder. */
export interface NativeStarted {
  id: string;
  /** The microphone's name, for "No sound from …". */
  device: string;
  /** Whether the computer's sound is being recorded too. */
  computerSound: boolean;
  /** Something to say that didn't stop the recording (the computer's sound not allowed). */
  problem?: string | null;
}

/** How a recording on the platform's recorder is going. */
export interface NativeStatus {
  recording: boolean;
  /** Seconds recorded, pauses left out. */
  seconds: number;
  /** How loud it is now, 0 to 1. */
  level: number;
  paused: boolean;
  /** Paused by the system: a phone call on iOS. */
  interrupted?: boolean;
  /** Stopped outside the app (the notification's Stop on Android): finish it. */
  stopped?: boolean;
  device?: string;
  problem?: string | null;
}

/** A finished recording, a file on this device for `attachMeetingRecording`. */
export interface NativeFinished {
  id: string;
  path: string;
  seconds: number;
  mime: string;
}

/** A recording left from before, not yet kept with its meeting. */
export interface UnfinishedRecording extends NativeFinished {
  /** Milliseconds since 1970. */
  startedAt: number;
  /** What the UI gave at the start. */
  meta: string;
}

/** The apps' own meeting recorder, which goes on with the screen locked or the window hidden:
 *  AVAudioRecorder on iOS, a foreground service on Android, cpal on desktops. */
export interface NativeRecorder {
  /** Whether it can mix in the computer's sound (desktops). */
  abilities(): Promise<{ computerSound: boolean }>;
  start(computerSound: boolean, meta: string): Promise<NativeStarted>;
  /** Replaces the `meta` kept beside the recording being made. */
  note(meta: string): Promise<void>;
  status(): Promise<NativeStatus>;
  pause(): Promise<void>;
  resume(): Promise<void>;
  stop(): Promise<NativeFinished>;
  discard(): Promise<void>;
  unfinished(): Promise<UnfinishedRecording[]>;
  delete(id: string): Promise<void>;
}

/** What a notification is about, and what clicking it (or one of its buttons) asks for. */
export type ShellActionKind = "approval" | "meeting" | "app";

/** A notification or the menu bar's item was clicked: what for. */
export interface ShellAction {
  kind: ShellActionKind;
  /** The approval's or the event's ID. */
  id: string;
  /** "open", or a meeting's "join-transcribe" | "transcribe" | "join" | "dismiss"; the app's "settings". */
  action: string;
  /** What the UI gave with it (a meeting's event, as JSON). */
  data: string;
}

/** A meeting reminder, for the platform to show at `at` even if the window is hidden. */
export interface ShellReminder {
  id: string;
  title: string;
  /** "10:00 → 10:30 AM · Zoom". */
  body: string;
  /** When to show it, and when the meeting starts: milliseconds since 1970. */
  at: number;
  start: number;
  /** "zoom" | "meet" | "teams" | "webex" | "" (unknown, or no call link). */
  provider: string;
  /** Whether it has a call link: Join is offered only then. */
  link: boolean;
  data: string;
}

export type NotifyPermission = "granted" | "denied" | "prompt" | "unsupported";

export interface ShellInfo {
  platform: "macos" | "windows" | "linux" | "ios" | "ipados" | "android" | "web";
  notifications: NotifyPermission;
  /** Running on with the window closed (the menu bar or tray), and starting at login: desktops only. */
  background: { supported: boolean; running: boolean; atLogin: boolean; tray: boolean } | null;
}

/** The platform's side of notifications and running in the background: the apps' `shell`
 *  command (crates/drusite-app/src/shell.rs), or the browser's (lib/notify/shell.ts). */
export interface NativeShell {
  info(): Promise<ShellInfo>;
  /** Asks the system for permission to notify (only after the person chose to). */
  requestPermission(): Promise<NotifyPermission>;
  /** Shows a notification now; `id` replaces one shown before with it. */
  notify(n: { id: string; kind: ShellActionKind; title: string; body: string; data: string }): Promise<void>;
  /** Takes a notification away. */
  withdraw(id: string): Promise<void>;
  /** Replaces the meeting reminders: phones schedule them with the system, desktops keep them
   *  and show a notification and a floating panel. Snoozing is the platform's own. */
  schedule(reminders: ShellReminder[]): Promise<void>;
  /** Clicks waiting for the UI (from notifications, the panel and the menu bar), taken once. */
  actions(): Promise<ShellAction[]>;
  /** Calls `wake` when there are clicks to take. */
  listen(wake: () => void): () => void;
  /** What the menu bar's or tray's menu lists. */
  status(s: { meetings: { id: string; title: string; when: string; link: boolean; data: string }[]; approvals: { id: string; name: string }[] }): Promise<void>;
  setBackground(b: { running: boolean; atLogin: boolean }): Promise<ShellInfo>;
  /** The clipboard's picture when a paste in the webview leaves it out (a Mac's HEIC screenshot),
   *  in base64; null when there's none. The Mac app only. */
  clipboardPicture?(): Promise<{ mime: string; data: string } | null>;
}

/** Carries commands to the core and events back. */
export interface Transport {
  call(command: Command): Promise<Response>;
  /** Calls `handler` for every core event until the returned function is called. */
  subscribe(handler: (event: Event) => void): () => void;
  /** Asks the person for a folder, where the platform can (desktops). */
  /** The system's folder picker, titled `title`; desktops only. */
  pickFolder?: (title: string) => Promise<string | null>;
  /** The system's file picker, for files ending in one of `extensions`; desktops only. */
  pickFile?: (title: string, extensions: string[]) => Promise<string | null>;
  /** The browser version: the server is the one the page came from, and signing in goes there. */
  web?: boolean;
  /** The apps' native meeting recorder; the browser records with its own instead. */
  recorder?: NativeRecorder;
  /** The apps' notifications, menu bar and background running; the browser has its own. */
  shell?: NativeShell;
}

/** A failed command, with the core's error code. */
export class CoreError extends Error {
  readonly code: ApiError["code"];

  constructor(error: ApiError) {
    super(error.message);
    this.name = "CoreError";
    this.code = error.code;
  }
}

function isApiError(value: unknown): value is ApiError {
  return (
    typeof value === "object" &&
    value !== null &&
    "code" in value &&
    "message" in value
  );
}

export class CoreClient {
  private readonly edited = new Set<(page: PageId) => void>();

  constructor(private readonly transport: Transport) {}

  /** Called with the page each time an edit made here is in the core, which sends no event for it. */
  onEdited(handler: (page: PageId) => void): () => void {
    this.edited.add(handler);
    return () => this.edited.delete(handler);
  }

  subscribe(handler: (event: Event) => void): () => void {
    return this.transport.subscribe(handler);
  }

  /** The apps' notifications and background running, or null in the browser. */
  get shell(): NativeShell | null {
    return this.transport.shell ?? null;
  }

  /** The platform's meeting recorder, or null in the browser. */
  get recorder(): NativeRecorder | null {
    return this.transport.recorder ?? null;
  }

  private async call<T extends Response["type"]>(
    command: Command,
    expected: T,
  ): Promise<Extract<Response, { type: T }>> {
    const result = await this.answer(command, expected);
    // A page made here is one being worked on, as much as one changed.
    const made = result as Response;
    const page = editedPage(command) ?? (made.type === "pageCreated" || made.type === "databaseCreated" ? made.page.id : null);
    if (page) for (const f of editListeners) f(page);
    return result;
  }

  private async answer<T extends Response["type"]>(
    command: Command,
    expected: T,
  ): Promise<Extract<Response, { type: T }>> {
    let response: Response;
    try {
      response = await this.transport.call(command);
    } catch (error) {
      throw isApiError(error) ? new CoreError(error) : error;
    }
    if (response.type !== expected) {
      throw new Error(
        `core answered ${command.type} with ${response.type}, expected ${expected}`,
      );
    }
    return response as Extract<Response, { type: T }>;
  }

  async listPages(): Promise<PageInfo[]> {
    return (await this.call({ type: "listPages" }, "pages")).pages;
  }

  /** Makes the Welcome page if this is a new install's first workspace (the core decides), and
   *  answers the pages. */
  async welcome(): Promise<PageInfo[]> {
    return (await this.call({ type: "welcome" }, "pages")).pages;
  }

  /**
   * Makes a page. Under `parent`, a block showing it goes at the end of the parent's text, unless
   * `placed`: the caller puts it in the text itself (the slash menu, on the line it's on).
   */
  async createPage(parent: PageId | null, title: string, placed = false): Promise<PageInfo> {
    return (
      await this.call({ type: "createPage", parent, title, placed }, "pageCreated")
    ).page;
  }

  /**
   * A page's first blocks, for a preview; mentions in them read as the pages' titles. With
   * `from`, for a link to one block, they start at that block (at the top if it's gone).
   */
  async peekPage(page: PageId, from?: BlockId): Promise<Block[]> {
    return (await this.call({ type: "peekPage", page, from: from ?? null }, "pagePeek")).blocks;
  }

  /** The pages that link to `page` (links, mentions, blocks showing it). */
  async backlinks(page: PageId): Promise<Backlink[]> {
    return (await this.call({ type: "backlinks", page }, "backlinks")).links;
  }

  /** Turns a block of an open page into a subpage holding what's nested under it. */
  async turnIntoPage(page: PageId, block: BlockId): Promise<PageInfo> {
    return (await this.call({ type: "turnIntoPage", page, block }, "pageCreated")).page;
  }

  /** The meeting notes for a calendar event: made the first time, the same page after. */
  async openEventNote(event: CalendarEvent): Promise<PageInfo> {
    return (await this.call({ type: "openEventNote", event }, "meetingStarted")).page;
  }

  async setPageIcon(page: PageId, icon: PageIcon | null): Promise<void> {
    await this.call({ type: "setPageIcon", page, icon }, "done");
  }

  /** The workspace's icon library, in name order. */
  async workspaceIcons(): Promise<WorkspaceIcon[]> {
    return (await this.call({ type: "workspaceIcons" }, "workspaceIcons")).icons;
  }

  /** Saves a picture to the workspace's icon library as `name`; the library after. */
  async addWorkspaceIcon(name: string, file: PageFile): Promise<WorkspaceIcon[]> {
    return (await this.call({ type: "addWorkspaceIcon", name, file }, "workspaceIcons")).icons;
  }

  async renameWorkspaceIcon(id: string, name: string): Promise<WorkspaceIcon[]> {
    return (await this.call({ type: "renameWorkspaceIcon", id, name }, "workspaceIcons")).icons;
  }

  /** Takes an icon out of the library; pages and callouts using it keep it. */
  async removeWorkspaceIcon(id: string): Promise<WorkspaceIcon[]> {
    return (await this.call({ type: "removeWorkspaceIcon", id }, "workspaceIcons")).icons;
  }

  async setPageCover(page: PageId, cover: PageCover | null): Promise<void> {
    await this.call({ type: "setPageCover", page, cover }, "done");
  }

  async setPageDescription(page: PageId, description: string): Promise<void> {
    await this.call({ type: "setPageDescription", page, description }, "done");
  }

  /** Marks a page as a template ("Use as template"), or takes the mark away. */
  async setPageTemplate(page: PageId, template: boolean): Promise<void> {
    await this.call({ type: "setPageTemplate", page, template }, "done");
  }

  /** Puts a tag on a page, or takes it off; a name no page has yet makes a new tag. */
  async setPageTag(page: PageId, tag: string, on: boolean): Promise<void> {
    await this.call({ type: "setPageTag", page, tag, on }, "done");
  }

  /** Renames a tag on every page that has it; to another tag's name, the two become one. */
  async renameTag(tag: string, name: string): Promise<void> {
    await this.call({ type: "renameTag", tag, name }, "done");
  }

  async setTagColor(tag: string, color: Color): Promise<void> {
    await this.call({ type: "setTagColor", tag, color }, "done");
  }

  /** Takes a tag off every page that has it. */
  async removeTag(tag: string): Promise<void> {
    await this.call({ type: "removeTag", tag }, "done");
  }

  /** Locks a page against changes, or unlocks it (⋯ → Lock page). */
  async setPageLocked(page: PageId, locked: boolean): Promise<void> {
    await this.call({ type: "setPageLocked", page, locked }, "done");
  }

  /** Sets "Expand in sidebar" for a page and everything inside it. */
  async setPageExpand(page: PageId, expand: boolean): Promise<void> {
    await this.call({ type: "setPageExpand", page, expand }, "done");
  }

  async renamePage(page: PageId, title: string): Promise<void> {
    await this.call({ type: "renamePage", page, title }, "done");
  }

  async movePage(
    page: PageId,
    parent: PageId | null,
    index: number,
  ): Promise<void> {
    await this.call({ type: "movePage", page, parent, index }, "done");
  }

  async deletePage(page: PageId): Promise<void> {
    await this.call({ type: "deletePage", page }, "done");
  }

  /** What's in the trash, most recent first. */
  async trash(): Promise<TrashItem[]> {
    return (await this.call({ type: "trash" }, "trash")).pages;
  }

  async restorePage(page: PageId): Promise<void> {
    await this.call({ type: "restorePage", page }, "done");
  }

  /** A page was looked at: noted for analytics (once per page per 30 minutes). */
  async recordView(page: PageId): Promise<void> {
    await this.call({ type: "recordView", page }, "done");
  }

  /** Views not sent to the server yet. */
  async pendingViews(): Promise<PendingView[]> {
    return (await this.call({ type: "pendingViews" }, "views")).views;
  }

  /** The server has these views. */
  async viewsSent(ids: number[]): Promise<void> {
    await this.call({ type: "viewsSent", ids }, "done");
  }

  /** The workspaces on this device and in the account. */
  async listWorkspaces(): Promise<WorkspaceInfo[]> {
    return (await this.call({ type: "listWorkspaces" }, "workspaces"))
      .workspaces;
  }

  /** Makes a new workspace here and opens it. */
  async createWorkspace(
    name: string,
    icon: string,
    encrypted = false,
  ): Promise<WorkspaceInfo[]> {
    return (
      await this.call(
        { type: "createWorkspace", name, icon, encrypted },
        "workspaces",
      )
    ).workspaces;
  }

  /** Opens another workspace; `workspaceChanged` follows. */
  async switchWorkspace(workspace: WorkspaceId): Promise<void> {
    await this.call({ type: "switchWorkspace", workspace }, "done");
  }

  /** Renames the open workspace or changes its icon (`null` leaves it). */
  async updateWorkspace(
    name: string | null,
    icon: string | null,
  ): Promise<void> {
    await this.call({ type: "updateWorkspace", name, icon }, "done");
  }

  /** Deletes this device's copy of a workspace (not the open one). */
  async removeWorkspace(workspace: WorkspaceId, force: boolean): Promise<void> {
    await this.call({ type: "removeWorkspace", workspace, force }, "done");
  }

  /**
   * One call to the server's API, as this device: `path` is under `api/v1/`, and `ws/…` is the
   * open workspace's. Answers the server's JSON.
   */
  async api<T>(
    method: "GET" | "POST" | "PUT" | "PATCH" | "DELETE",
    path: string,
    body?: unknown,
  ): Promise<T> {
    const out = await this.call(
      {
        type: "api",
        method,
        path,
        body: body === undefined ? null : JSON.stringify(body),
      },
      "api",
    );
    return JSON.parse(out.body || "null") as T;
  }

  /**
   * End-to-end encryption's commands (Phase 11), which `lib/security/flow.ts` makes: the core does
   * the cryptography and keeps the keys.
   */
  async e2ee<T extends Response["type"]>(
    command: Command,
    expected: T,
  ): Promise<Extract<Response, { type: T }>> {
    return this.call(command, expected);
  }

  /**
   * A page's versions, newest first, grouped by `window` seconds (0: every change): the newest, or
   * those before the version `before`. `earlier` says whether there are more.
   */
  async pageHistory(
    page: PageId,
    window: number,
    part: { before?: string; limit?: number; onlyNamed?: boolean } = {},
  ): Promise<History> {
    return (
      await this.call({ type: "pageHistory", page, window, ...part }, "history")
    ).history;
  }

  /**
   * A version as it looked, with what changed since `compare` highlighted, or else since the one
   * before it in the list grouped by `window`.
   */
  async pageVersion(
    page: PageId,
    version: string,
    compare: string | null,
    window?: number,
  ): Promise<VersionView> {
    return (
      await this.call(
        {
          type: "pageVersion",
          page,
          version,
          compare,
          ...(window === undefined ? {} : { window }),
        },
        "version",
      )
    ).version;
  }

  /** Puts a page back to a version, as a new edit. */
  async restoreVersion(page: PageId, version: string): Promise<void> {
    await this.call({ type: "restoreVersion", page, version }, "done");
  }

  /** Names a version, or takes its name away (`null`). */
  async nameVersion(
    page: PageId,
    version: string,
    name: string | null,
  ): Promise<void> {
    await this.call({ type: "nameVersion", page, version, name }, "done");
  }

  async deleteForever(page: PageId): Promise<void> {
    await this.call({ type: "deleteForever", page }, "done");
  }

  async emptyTrash(): Promise<void> {
    await this.call({ type: "emptyTrash" }, "done");
  }

  /** Keeps a file (`data` in base64) on the device and returns the block kind for it. */
  async addAttachment(
    name: string,
    mime: string,
    data: string,
  ): Promise<BlockKind> {
    return (
      await this.call({ type: "addAttachment", name, mime, data }, "attachment")
    ).kind;
  }

  /** A file, in base64. Fails with code `notHere` while it's still coming from the server. */
  async readAttachment(blob: string): Promise<string> {
    return (await this.call({ type: "readAttachment", blob }, "attachmentData"))
      .data;
  }

  /**
   * A picture in a format every screen shows: a HEIC one as a JPEG (with that type), any other
   * as it is (type null). Fails with code `notHere` while it's still coming from the server.
   */
  async readPicture(blob: string): Promise<{ data: string; mime: string | null }> {
    const { data, mime } = await this.call({ type: "readPicture", blob }, "picture");
    return { data, mime };
  }

  /** The Markdown bridge, or null where there is none (phones, the browser). */
  async bridgeStatus(): Promise<BridgeStatus | null> {
    try {
      return (await this.call({ type: "bridgeStatus" }, "bridge")).status;
    } catch (e) {
      if (e instanceof CoreError && e.code === "unsupported") return null;
      throw e;
    }
  }

  /** Turns the Markdown bridge on with `folder`, or off. */
  /** `force`: even one that holds another workspace's pages, refused otherwise (`otherWorkspace`). */
  async setBridgeFolder(folder: string | null, force = false): Promise<BridgeStatus> {
    return (await this.call({ type: "setBridgeFolder", folder, force }, "bridge"))
      .status;
  }

  /** Imports a folder of Markdown notes as new pages. */
  async importFolder(folder: string): Promise<ImportReport> {
    return (await this.call({ type: "importFolder", folder }, "imported"))
      .report;
  }

  /** Agents: this computer's endpoint and tokens, and what agents did here and on the server. */
  async agents(): Promise<Omit<Extract<Response, { type: "agents" }>, "type">> {
    const { type: _, ...rest } = await this.call({ type: "agents" }, "agents");
    return rest;
  }

  /** What agents changed: one page, newest first, filtered; `next` is where the page after it starts. */
  async agentActivity(query: AgentActivityQuery): Promise<Omit<Extract<Response, { type: "agentActivity" }>, "type">> {
    const { type: _, ...rest } = await this.call({ type: "agentActivity", query }, "agentActivity");
    return rest;
  }

  async setLocalAgents(enabled: boolean, port: number): Promise<void> {
    await this.call({ type: "setLocalAgents", enabled, port }, "done");
  }

  /** A token for an agent on this computer: shown only now. */
  async createAgentToken(
    name: string,
    access: AgentAccess,
  ): Promise<{ token: string; url: string }> {
    const { token, url } = await this.call(
      { type: "createAgentToken", name, access },
      "agentToken",
    );
    return { token, url };
  }

  async revokeAgentToken(id: string): Promise<void> {
    await this.call({ type: "revokeAgentToken", id }, "done");
  }

  /** Takes back one agent call; whatever changed since stays. */
  async undoAgentCall(id: string, source: AgentSource): Promise<void> {
    await this.call({ type: "undoAgentCall", id, source }, "done");
  }

  /** AI: the kinds of provider there are, the ones set up on this device, and each feature's choice. */
  async ai(): Promise<Omit<Extract<Response, { type: "ai" }>, "type">> {
    const { type: _, ...rest } = await this.call({ type: "ai" }, "ai");
    return rest;
  }

  /** Adds a provider (no `id`) or changes one. A null key keeps the saved one; "" removes it. */
  async saveAiProvider(p: {
    id: string | null;
    kind: AiKind;
    name: string;
    baseUrl: string | null;
    apiKey: string | null;
  }): Promise<AiProvider> {
    return (
      await this.call({ type: "saveAiProvider", ...p }, "aiProviderSaved")
    ).provider;
  }

  async deleteAiProvider(id: string): Promise<void> {
    await this.call({ type: "deleteAiProvider", id }, "done");
  }

  async setAiFeature(
    feature: AiFeature,
    choice: AiChoice | null,
  ): Promise<void> {
    await this.call({ type: "setAiFeature", feature, choice }, "done");
  }

  async aiModels(provider: string): Promise<AiModel[]> {
    return (await this.call({ type: "aiModels", provider }, "aiModels")).models;
  }

  /** Test connection: the models, then a tiny request to each model given. */
  async testAiProvider(
    provider: string,
    chatModel: string | null,
    embeddingModel: string | null,
  ): Promise<AiCheckStep[]> {
    return (
      await this.call(
        { type: "testAiProvider", provider, chatModel, embeddingModel },
        "aiCheck",
      )
    ).steps;
  }

  /** Which of a device provider's models show in Ask, and models added by hand. */
  async setAiModels(provider: string, models: AiModel[]): Promise<void> {
    await this.call({ type: "setAiModels", provider, models }, "done");
  }

  /** The AI on the server: its own providers, this account's, and the account's choices. */
  async accountAi(): Promise<AccountAi> {
    return (await this.call({ type: "accountAi" }, "accountAi")).ai;
  }

  /** Adds a provider to the account (its key kept on the server) or changes one. */
  async saveAccountAiProvider(p: {
    id: string | null;
    kind: AiKind;
    name: string;
    baseUrl: string | null;
    apiKey: string | null;
  }): Promise<{ provider: AiProvider; keyDropped: boolean }> {
    const { provider, keyDropped } = await this.call(
      { type: "saveAccountAiProvider", ...p },
      "accountAiProviderSaved",
    );
    return { provider, keyDropped };
  }

  async deleteAccountAiProvider(id: string): Promise<void> {
    await this.call({ type: "deleteAccountAiProvider", id }, "done");
  }

  /** What a server or account provider lists now. */
  async accountAiModels(provider: string): Promise<AiModel[]> {
    return (await this.call({ type: "accountAiModels", provider }, "aiModels"))
      .models;
  }

  async setAccountAiModels(provider: string, models: AiModel[]): Promise<void> {
    await this.call({ type: "setAccountAiModels", provider, models }, "done");
  }

  /** Test connection for a server or account provider, run by the server. */
  async testAccountAiProvider(
    provider: string,
    chatModel: string | null,
    embeddingModel: string | null,
  ): Promise<AiCheckStep[]> {
    return (
      await this.call(
        { type: "testAccountAiProvider", provider, chatModel, embeddingModel },
        "aiCheck",
      )
    ).steps;
  }

  /** The model a feature starts with, as `place:provider/model`, synced with the account. */
  async setAiChoice(feature: AiTask, model: string | null): Promise<void> {
    await this.call({ type: "setAiChoice", feature, model }, "done");
  }

  /** A new meeting: a row of the meetings database (made on first use) with its tabs. */
  /** `at` is local, `YYYY-MM-DDTHH:MM`. */
  async startMeeting(title: string, at: string): Promise<PageInfo> {
    return (
      await this.call({ type: "startMeeting", title, at }, "meetingStarted")
    ).page;
  }

  /** Puts a meeting's recording at the top of its Transcript tab. */
  async attachMeetingAudio(
    page: PageId,
    name: string,
    mime: string,
    data: string,
  ): Promise<BlockKind> {
    return (
      await this.call(
        { type: "attachMeetingAudio", page, name, mime, data },
        "attachment",
      )
    ).kind;
  }

  /** Puts a recording the app's recorder made at the top of a meeting's Transcript tab, read
   *  from its file (then deleted), rather than sent over as base64. */
  async attachMeetingRecording(
    page: PageId,
    path: string,
    name: string,
    mime: string,
  ): Promise<BlockKind> {
    return (
      await this.call(
        { type: "attachMeetingRecording", page, path, name, mime },
        "attachment",
      )
    ).kind;
  }

  /** What a meeting is doing, in its row's Status. */
  async setMeetingStatus(page: PageId, status: string | null): Promise<void> {
    await this.call({ type: "setMeetingStatus", page, status }, "done");
  }

  /** Transcribes a meeting's recording, under it in the Transcript tab: on the server, or on this
   *  device for its own models. With `summaries` it's summarised after too (no app asks that now). */
  async transcribeMeeting(m: {
    page: PageId;
    blob: string;
    name: string;
    mime: string;
    transcription: string;
    summaries: string | null;
    language: string | null;
  }): Promise<void> {
    await this.call({ type: "transcribeMeeting", ...m }, "done");
  }

  /** Writes a meeting's summary from its transcript and notes, in place of the Summary tab's. */
  async summarizeMeeting(page: PageId, summaries: string): Promise<void> {
    await this.call({ type: "summarizeMeeting", page, summaries }, "done");
  }

  async stopMeeting(page: PageId): Promise<void> {
    await this.call({ type: "stopMeeting", page }, "done");
  }

  /** Asks for a folder; null if the person cancels or the platform can't. */
  async pickFolder(title: string): Promise<string | null> {
    return (await this.transport.pickFolder?.(title)) ?? null;
  }

  /** The browser version (see `Transport.web`). */
  get web(): boolean {
    return !!this.transport.web;
  }

  /** Whether this platform can give a file's path (desktops); elsewhere files come as bytes. */
  get canPickFile(): boolean {
    return !!this.transport.pickFile;
  }

  async pickFile(title: string, extensions: string[]): Promise<string | null> {
    return (await this.transport.pickFile?.(title, extensions)) ?? null;
  }

  // ---- Databases ----

  async createDatabase(
    parent: PageId | null,
    title: string,
    inline: boolean,
    template: Template,
    placed = false,
  ): Promise<{ page: PageInfo; schema: Schema }> {
    const { page, schema } = await this.call(
      { type: "createDatabase", parent, title, inline, template, placed },
      "databaseCreated",
    );
    return { page, schema };
  }

  async database(database: PageId): Promise<Schema> {
    return (await this.call({ type: "database", database }, "database")).schema;
  }

  /** What a view shows; with `adjust`, under that filter and those sorts instead of its own,
   *  without saving them. */
  async queryView(database: PageId, view: string | null, adjust: ViewAdjust | null = null): Promise<ViewResult> {
    return (
      await this.call(
        { type: "queryView", database, view, clock: clock(), adjust },
        "view",
      )
    ).result;
  }

  async rowCells(
    row: PageId,
  ): Promise<{ schema: Schema | null; row: RowView | null }> {
    const { schema, row: r } = await this.call(
      { type: "rowCells", row, clock: clock() },
      "rowCells",
    );
    return { schema, row: r };
  }

  async putProperty(
    database: PageId,
    property: PropertyDef,
    twinName: string | null = null,
  ): Promise<Schema> {
    return (
      await this.call(
        { type: "putProperty", database, property, twinName },
        "database",
      )
    ).schema;
  }

  async deleteProperty(database: PageId, property: string): Promise<Schema> {
    return (
      await this.call(
        { type: "deleteProperty", database, property },
        "database",
      )
    ).schema;
  }

  async putView(database: PageId, view: View): Promise<Schema> {
    return (await this.call({ type: "putView", database, view }, "database"))
      .schema;
  }

  async deleteView(database: PageId, view: string): Promise<Schema> {
    return (await this.call({ type: "deleteView", database, view }, "database"))
      .schema;
  }

  async setCell(
    row: PageId,
    property: string,
    value: Value | null,
  ): Promise<void> {
    await this.call({ type: "setCell", row, property, value }, "done");
  }

  /** A copy of a database's row, after it: its values, its look and its content. */
  async duplicateRow(row: PageId): Promise<PageInfo> {
    return (await this.call({ type: "duplicateRow", row }, "pageCreated")).page;
  }

  async createRow(
    database: PageId,
    title: string,
    values: CellValue[] = [],
    after: PageId | null = null,
  ): Promise<PageInfo> {
    return (
      await this.call(
        { type: "createRow", database, title, values, after },
        "pageCreated",
      )
    ).page;
  }

  async checkFormula(
    database: PageId,
    expression: string,
  ): Promise<FormulaCheck> {
    return (
      await this.call(
        { type: "checkFormula", database, expression },
        "formulaCheck",
      )
    ).check;
  }

  /** Imports a Notion export: its `.zip` or the folder it unzips to (desktops). */
  async importNotion(path: string): Promise<NotionReport> {
    return (await this.call({ type: "importNotion", path }, "notionImported"))
      .report;
  }

  /** Imports a Notion export from its bytes (base64). */
  /** The open workspace as a zip in Notion's Markdown & CSV layout, made on this device. */
  async exportWorkspace(): Promise<Extract<Response, { type: "exported" }>> {
    return await this.call({ type: "exportWorkspace" }, "exported");
  }

  async importNotionData(name: string, data: string): Promise<NotionReport> {
    return (
      await this.call(
        { type: "importNotionData", name, data },
        "notionImported",
      )
    ).report;
  }

  /** Imports from Notion's API; a token given is kept for next time, none uses the kept one. */
  async importNotionApi(token: string | null): Promise<NotionReport> {
    return (
      await this.call({ type: "importNotionApi", token }, "notionImported")
    ).report;
  }

  async notionToken(): Promise<boolean> {
    return (await this.call({ type: "notionToken" }, "notionToken")).saved;
  }

  async forgetNotionToken(): Promise<void> {
    await this.call({ type: "forgetNotionToken" }, "done");
  }

  async openPage(page: PageId): Promise<PageView> {
    return (await this.call({ type: "openPage", page }, "opened")).view;
  }

  async closePage(page: PageId): Promise<void> {
    await this.call({ type: "closePage", page }, "done");
  }

  async edit(page: PageId, edits: Edit[]): Promise<EditOutcome> {
    const { outcome } = await this.call({ type: "edit", page, edits }, "edited");
    for (const handler of this.edited) handler(page);
    return outcome;
  }

  async createCanvas(parent: PageId | null, title: string, placed = false): Promise<PageInfo> {
    return (
      await this.call({ type: "createCanvas", parent, title, placed }, "pageCreated")
    ).page;
  }

  /** Changes an open canvas's shapes, as one change. */
  async editCanvas(page: PageId, edits: ShapeEdit[]): Promise<EditOutcome> {
    return (await this.call({ type: "editCanvas", page, edits }, "edited"))
      .outcome;
  }

  /** Asks GitHub for a newer Drusite. Unsupported on the web, which updates with its server. */
  async checkForUpdates(prereleases: boolean): Promise<UpdateCheck> {
    return (
      await this.call({ type: "checkForUpdates", prereleases }, "updateCheck")
    ).check;
  }

  /** Downloads, installs and restarts into `version`; it doesn't come back when it works. */
  async installUpdate(version: string, prereleases: boolean): Promise<void> {
    await this.call({ type: "installUpdate", version, prereleases }, "done");
  }

  async openReleaseLink(url: string): Promise<void> {
    await this.call({ type: "openReleaseLink", url }, "done");
  }

  /** Opens a web or email link from a page outside the app. Unsupported on the web. */
  async openWebLink(url: string): Promise<void> {
    await this.call({ type: "openWebLink", url }, "done");
  }

  async accountStatus(): Promise<AccountStatus> {
    return (await this.call({ type: "accountStatus" }, "account")).status;
  }

  /** Starts signing in to `server` in the system browser; progress arrives as `accountChanged`. */
  async signIn(server: string): Promise<void> {
    await this.call({ type: "signIn", server }, "done");
  }

  async cancelSignIn(): Promise<void> {
    await this.call({ type: "cancelSignIn" }, "done");
  }

  /**
   * Signs out. In a browser that deletes its copy of the notes, so it's refused while some may not
   * have reached the server, unless `force`.
   */
  async signOut(force = false): Promise<void> {
    await this.call({ type: "signOut", force }, "done");
  }

  async setProperty(
    page: PageId,
    name: string,
    value: PropertyValue | null,
  ): Promise<void> {
    await this.call({ type: "setProperty", page, name, value }, "done");
  }

  /** Gives a page's property another name, with its value and options; refused if it's taken. */
  async renameProperty(page: PageId, name: string, to: string): Promise<void> {
    await this.call({ type: "renameProperty", page, name, to }, "done");
  }

  /** The properties pages have of their own, with the options there are to choose from on `page`. */
  async pageProperties(page: PageId | null): Promise<PageProperty[]> {
    return (await this.call({ type: "pageProperties", page }, "pageProperties")).properties;
  }

  /** Makes a property's options exactly these, on every page that has it. A new one has no ID
   *  (`""`): it's answered with the one it got. */
  async setPropertyOptions(page: PageId, name: string, options: SelectOption[]): Promise<SelectOption[]> {
    return (await this.call({ type: "setPropertyOptions", page, name, options }, "propertyOptions")).options;
  }

  /** The journal entry for `date` (YYYY-MM-DD, the device's own day), made if there isn't one. */
  async openJournalDay(
    date: string,
  ): Promise<{ page: PageInfo; created: boolean }> {
    const { page, created } = await this.call(
      { type: "openJournalDay", date },
      "journalDay",
    );
    return { page, created };
  }

  /**
   * Makes one of two entries for the same day, line by line: `from`'s text goes into `into`, and
   * `from` to the trash. Lines they answer differently are then among `pageClashes`.
   */
  async joinJournalEntries(into: PageId, from: PageId): Promise<void> {
    await this.call({ type: "joinJournalEntries", into, from }, "done");
  }

  /** Two pages side by side, line by line. */
  async compareEntries(left: PageId, right: PageId): Promise<ComparedLine[]> {
    return (await this.call({ type: "compareEntries", left, right }, "comparison")).rows;
  }

  /**
   * The page's lines that two devices answered differently and nobody has chosen between, and which
   * answer counts of those somebody has, by the clash's ID.
   */
  async pageClashes(page: PageId): Promise<{ clashes: Clash[]; settled: Map<string, string> }> {
    const { clashes, settled } = await this.call({ type: "pageClashes", page }, "clashes");
    return { clashes, settled: new Map(settled.map((s) => [s.id, s.keep])) };
  }

  /** Keeps one answer, or all of them (null). Returns what `unsettleClash` takes it back with. */
  async settleClash(page: PageId, clash: string, keep: string | null): Promise<string> {
    return (await this.call({ type: "settleClash", page, clash, keep }, "clashSettled")).undo;
  }

  async unsettleClash(page: PageId, undo: string): Promise<void> {
    await this.call({ type: "unsettleClash", page, undo }, "done");
  }

  /**
   * The journal entry for `date` if there is one, or else how a new one would start (its
   * title and the template's blocks). Nothing is stored: the entry is made by
   * `openJournalDay`, on the first change.
   */
  async peekJournalDay(date: string): Promise<{ page: PageInfo | null; draft: JournalDraft | null }> {
    const { page, draft } = await this.call({ type: "peekJournalDay", date }, "journalPeek");
    return { page, draft };
  }

  async queryPages(query: PageQuery): Promise<PageInfo[]> {
    return (await this.call({ type: "queryPages", query }, "pages")).pages;
  }

  async settings(): Promise<Settings> {
    return (await this.call({ type: "settings" }, "settings")).settings;
  }

  async setSetting(setting: Setting): Promise<Settings> {
    return (await this.call({ type: "setSetting", setting }, "settings"))
      .settings;
  }

  /** Full-text search of this device's pages, best first, one hit per page; with `tags`, only
   *  pages that have them all (without words, every such page, the newest first). */
  async search(query: string, limit = 20, tags: string[] = []): Promise<SearchHit[]> {
    return (await this.call({ type: "search", query, tags, limit }, "searchResults"))
      .hits;
  }

  /** Whether Ask your notes works with this device's server, and with what. */
  async askStatus(): Promise<AskStatus> {
    return (await this.call({ type: "askStatus" }, "askStatus")).status;
  }

  /** The saved conversations, most recent first. */
  async conversations(): Promise<ConversationSummary[]> {
    return (await this.call({ type: "conversations" }, "conversations"))
      .conversations;
  }

  async conversation(id: string): Promise<Conversation> {
    return (await this.call({ type: "conversation", id }, "conversation"))
      .conversation;
  }

  async renameConversation(id: string, title: string): Promise<void> {
    await this.call({ type: "renameConversation", id, title }, "done");
  }

  async deleteConversation(id: string): Promise<void> {
    await this.call({ type: "deleteConversation", id }, "done");
  }

  /**
   * Asks the notes, or only `page` and the pages inside it. The answer comes as `ask` events
   * naming `request`; this resolves once it's on its way.
   */
  async ask(
    request: string,
    conversation: string | null,
    question: string,
    today: string | null,
    page: PageId | null = null,
    model: string | null = null,
  ): Promise<void> {
    await this.call(
      { type: "ask", request, conversation, question, today, page, model },
      "done",
    );
  }

  /** Stops following an answer; the server still finishes and saves it. */
  async cancelAsk(request: string): Promise<void> {
    await this.call({ type: "cancelAsk", request }, "done");
  }

  /** How a page is shared to the web, from the server (or what the workspace last heard). */
  async share(page: PageId): Promise<ShareInfo> {
    return (await this.call({ type: "share", page }, "share")).share;
  }

  /** Publishes a page to the web, or changes how. */
  async publish(page: PageId, change: ShareChange): Promise<ShareInfo> {
    return (await this.call({ type: "publish", page, change }, "share")).share;
  }

  /** Takes a page off the web at once. */
  async unpublish(page: PageId): Promise<ShareInfo> {
    return (await this.call({ type: "unpublish", page }, "share")).share;
  }

  /** A new link for a published page; the old one stops working. */
  async regenerateShareLink(page: PageId): Promise<ShareInfo> {
    return (await this.call({ type: "regenerateShareLink", page }, "share"))
      .share;
  }

  /** Tells the core the UI is showing what it opened (benchmarks wait for this). */
  async ready(): Promise<void> {
    await this.call({ type: "ready" }, "done");
  }
}

/** Who's told when a page is changed from this device (Home's Recently edited). */
const editListeners = new Set<(page: PageId) => void>();

/** Calls `f` with each page changed from here: its text, title, icon, cover, description or a
 *  value. Returns what stops it. */
export function onPageEdited(f: (page: PageId) => void): () => void {
  editListeners.add(f);
  return () => editListeners.delete(f);
}

/** The page a command changes, for those that change one. */
function editedPage(c: Command): PageId | null {
  switch (c.type) {
    case "edit":
    case "renamePage":
    case "setPageIcon":
    case "setPageCover":
    case "setPageDescription":
    case "setPageTag":
    case "setProperty":
    case "renameProperty":
    case "setPropertyOptions":
      return c.page;
    case "setCell":
      return c.row;
    default:
      return null;
  }
}
