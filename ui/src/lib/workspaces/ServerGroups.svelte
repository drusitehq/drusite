<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!-- Settings › Server › Groups (the server's admins, DRU-13): the sign-in providers' groups,
     whom each is opened to and where it's mapped; opening a group to a workspace owner; taking
     one out of every workspace; and what the provider last said about one account's groups. -->
<script lang="ts">
  import { onMount } from "svelte";

  import type { CoreClient } from "../../core/client";
  import { reportError } from "../../core/errors";
  import { formatDateTime } from "../../core/time";
  import { plural, t } from "../i18n/i18n";
  import Icon from "../ui/Icon.svelte";
  import ScimTokens from "./ScimTokens.svelte";

  let { client }: { client: CoreClient } = $props();

  interface Provider {
    id: string;
    name: string;
    refreshes: boolean;
    minutes: number;
    adminGroups: string[];
    scim: boolean;
  }
  interface Person {
    user: string;
    name: string;
    email: string;
  }
  interface Place {
    workspace: string;
    name: string;
    role: string;
  }
  interface Group {
    provider: string;
    group: string;
    /** Its name (a SCIM group's `group` is its ID). */
    label: string;
    people: number;
    openedTo: Person[];
    mappedIn: Place[];
  }
  interface View {
    providers: Provider[];
    groups: Group[];
    more: boolean;
  }
  interface Identity {
    provider: string;
    providerName: string;
    groups: string[];
    readAt: number | null;
    claim: string;
    refreshes: boolean;
    nextRead: number | null;
    error: string | null;
    failedAt: number | null;
  }
  interface Report {
    user: string;
    name: string;
    email: string;
    admin: boolean;
    identities: Identity[];
    roles: Place[];
  }

  const ROLE: Record<string, string> = { owner: t("Owner"), editor: t("Editor"), viewer: t("Viewer") };

  let view = $state<View | null>(null);
  let problem = $state<string | null>(null);
  let query = $state("");
  let openTo = $state<Record<string, string>>({});
  let confirmForget = $state<string | null>(null);
  /** The group whose "open to" field is showing: one at a time, so a long list stays a list. */
  let opening = $state<string | null>(null);
  let email = $state("");
  let report = $state<Report | null>(null);
  let busy = $state(false);

  const key = (g: Group) => `${g.provider}\n${g.group}`;

  /** Where a group is mapped, as "Name (Role)", the same one counted once ("Personal (Viewer) ×3"):
   *  on a server of many people, many workspaces share a name. */
  function places(list: Place[]): string {
    const counts = new Map<string, number>();
    for (const m of list) {
      const label = `${m.name || t("Untitled")} (${ROLE[m.role] ?? m.role})`;
      counts.set(label, (counts.get(label) ?? 0) + 1);
    }
    return [...counts].map(([label, n]) => (n > 1 ? `${label} ×${n}` : label)).join(", ");
  }
  const providerName = (id: string) => view?.providers.find((p) => p.id === id)?.name ?? id;

  async function load() {
    try {
      view = await client.api<View>("GET", `api/v1/admin/groups?q=${encodeURIComponent(query.trim())}`);
      problem = null;
    } catch (e) {
      problem = reportError(e);
    }
  }

  let searching: ReturnType<typeof setTimeout> | undefined;
  function search() {
    clearTimeout(searching);
    searching = setTimeout(() => void load(), 250);
  }

  async function open(g: Group, e: SubmitEvent) {
    e.preventDefault();
    const to = (openTo[key(g)] ?? "").trim();
    if (!to) return;
    try {
      await client.api("POST", "api/v1/admin/groups/grants", { provider: g.provider, group: g.group, email: to });
      openTo[key(g)] = "";
      opening = null;
      await load();
    } catch (err) {
      problem = reportError(err);
    }
  }

  async function close(g: Group, p: Person) {
    try {
      await client.api("DELETE", "api/v1/admin/groups/grants", { provider: g.provider, group: g.group, user: p.user });
      await load();
    } catch (err) {
      problem = reportError(err);
    }
  }

  async function forget(g: Group) {
    try {
      await client.api("DELETE", `api/v1/admin/groups/${encodeURIComponent(g.provider)}/${encodeURIComponent(g.group)}`);
      confirmForget = null;
      await load();
    } catch (err) {
      problem = reportError(err);
    }
  }

  async function lookUp(e: SubmitEvent) {
    e.preventDefault();
    if (!email.trim()) return;
    try {
      report = await client.api<Report>("GET", `api/v1/admin/accounts?email=${encodeURIComponent(email.trim())}`);
      problem = null;
    } catch (err) {
      report = null;
      problem = reportError(err);
    }
  }

  async function readAgain() {
    if (!report) return;
    busy = true;
    try {
      report = await client.api<Report>("POST", `api/v1/admin/accounts/${report.user}/refresh`);
    } catch (err) {
      problem = reportError(err);
    } finally {
      busy = false;
    }
  }

  onMount(() => void load());
</script>

{#if problem}<p class="settings-problem" role="alert"><Icon name="info" size={14} />{problem}</p>{/if}

{#if view}
  <div class="set-group">
    <h3 class="set-title">{t("Sign-in providers")}</h3>
    {#each view.providers as p (p.id)}
      <div class="set-row">
        <div class="set-row-text">
          <span class="set-label">{p.name}</span>
          <span class="set-desc">
            {p.scim
              ? t("Accounts and groups are pushed by SCIM: changes apply within seconds.")
              : p.refreshes
                ? plural(p.minutes, "Groups are read at sign-in and again every minute.", "Groups are read at sign-in and again every {n} minutes.")
                : t("Groups are read only at sign-in: add offline_access to the provider's scopes to read them again on a schedule.")}
            {#if p.adminGroups.length > 0}· {t("Admins: {groups}", { groups: p.adminGroups.join(", ") })}{/if}
          </span>
          {#if p.scim}<ScimTokens {client} provider={p.id} name={p.name} />{/if}
        </div>
      </div>
    {/each}
  </div>

  <div class="set-group">
    <h3 class="set-title">{t("Groups")}</h3>
    <p class="set-desc">
      {t("A group opened to someone can be added to the workspaces they own. Admins can add any group to their own workspaces.")}
    </p>
    <input class="input" type="search" autocapitalize="off" spellcheck="false" placeholder={t("Find a group")} aria-label={t("Find a group")} bind:value={query} oninput={search} />
    {#if !query.trim()}<p class="set-desc">{t("Only groups in use are listed: search to find any other group by name.")}</p>{/if}
    {#each view.groups as g (key(g))}
      <div class="set-row">
        <div class="set-row-text">
          <span class="set-label">{g.label}</span>
          <span class="set-desc">
            {providerName(g.provider)} · {plural(g.people, "{n} person", "{n} people")}{#if g.mappedIn.length > 0}{" · "}{t("in {workspaces}", { workspaces: places(g.mappedIn) })}{/if}
          </span>
          {#if g.openedTo.length > 0}
            <span class="group-chips">
              {#each g.openedTo as p (p.user)}
                <span class="group-chip">
                  {p.email}
                  <button class="icon-btn small" aria-label={t("Close {group} to {email}", { group: g.label, email: p.email })} onclick={() => close(g, p)}>
                    <Icon name="x" size={12} />
                  </button>
                </span>
              {/each}
            </span>
          {/if}
          <form class="group-add" onsubmit={(e) => open(g, e)}>
            {#if opening === key(g)}
              <!-- svelte-ignore a11y_autofocus -->
              <input class="input" type="email" autocapitalize="off" spellcheck="false" autofocus placeholder={t("Open to (email)")} aria-label={t("Open {group} to (email)", { group: g.label })} bind:value={openTo[key(g)]} />
              <button class="btn small" type="submit">{t("Open")}</button>
              <button class="btn small ghost" type="button" onclick={() => (opening = null)}>{t("Cancel")}</button>
            {:else}
              <!-- Bordered, so it lines up as a button under the group's name, not floating text. -->
              <button class="btn small" type="button" onclick={() => (opening = key(g))}><Icon name="plus" size={14} />{t("Open to someone…")}</button>
            {/if}
            {#if g.mappedIn.length > 0 || g.openedTo.length > 0}
              {#if confirmForget === key(g)}
                <span class="inline-confirm">
                  <button class="btn small ghost" type="button" onclick={() => (confirmForget = null)}>{t("Cancel")}</button>
                  <button class="btn small danger solid" type="button" onclick={() => forget(g)}>{t("Take it out")}</button>
                </span>
              {:else}
                <button class="btn small ghost danger" type="button" onclick={() => (confirmForget = key(g))}>{t("Take out of every workspace")}</button>
              {/if}
            {/if}
          </form>
        </div>
      </div>
    {:else}
      {#if query.trim()}<p class="set-desc">{t("No groups yet: they appear as people sign in, or as a provider pushes them.")}</p>{/if}
    {/each}
    {#if view.more}<p class="set-desc">{t("More groups match: search to narrow them down.")}</p>{/if}
  </div>

  <div class="set-group">
    <h3 class="set-title">{t("An account's groups")}</h3>
    <p class="set-desc">{t("What the sign-in provider last said about someone's groups, and the roles those give them.")}</p>
    <form class="group-add" onsubmit={lookUp}>
      <input class="input" type="email" autocapitalize="off" spellcheck="false" placeholder="sam@example.com" aria-label={t("Email address")} bind:value={email} />
      <button class="btn" type="submit" disabled={!email.trim()}><Icon name="search" size={15} />{t("Look up")}</button>
    </form>
    {#if report}
      <div class="set-row">
        <div class="set-row-text">
          <span class="set-label">{report.name || report.email}{report.admin ? ` · ${t("server admin")}` : ""}</span>
          {#each report.identities as i (i.provider)}
            <span class="set-desc">
              {i.providerName}: {i.groups.length > 0 ? i.groups.join(", ") : t("no groups")}
              {#if i.readAt}· {t("read {date}", { date: formatDateTime(i.readAt) })}{/if}
              · {i.refreshes && i.nextRead ? t("next read {date}", { date: formatDateTime(i.nextRead) }) : t("read only at sign-in")}
            </span>
            {#if i.claim === "missing"}
              <span class="set-desc group-warning">{t("The provider sent no groups claim at the last sign-in.")}</span>
            {:else if i.claim === "overage"}
              <span class="set-desc group-warning">{t("The provider had too many groups to send, and they couldn't be fetched.")}</span>
            {/if}
            {#if i.error}
              <span class="set-desc group-warning">{i.error}{i.failedAt ? ` · ${formatDateTime(i.failedAt)}` : ""}</span>
            {/if}
          {:else}
            <span class="set-desc">{t("This account doesn't sign in through a provider.")}</span>
          {/each}
          {#if report.roles.length > 0}
            <span class="set-desc">{t("Roles from groups: {roles}", { roles: places(report.roles) })}</span>
          {/if}
        </div>
        {#if report.identities.some((i) => i.refreshes)}
          <button class="btn small" disabled={busy} onclick={readAgain}><Icon name="refresh-cw" size={14} />{t("Read again now")}</button>
        {/if}
      </div>
    {/if}
  </div>
{/if}
