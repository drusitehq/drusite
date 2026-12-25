<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  The one time an agent's token is shown: when it's made, or rotated. The token and the server's
  MCP address each on their own with a Copy button, and the configuration an MCP client takes, in
  the standard `mcpServers` JSON first and a few clients' own forms after. Any agent that speaks
  MCP over Streamable HTTP connects with these; none is assumed.
-->
<script lang="ts">
  import { onDestroy } from "svelte";

  import { type SetupForm, agentSetup, plainAddress, plainToken } from "./agent-setup";
  import { t } from "./i18n/i18n";
  import Icon from "./ui/Icon.svelte";
  import Modal from "./ui/Modal.svelte";

  let {
    title = t("Token created"),
    token,
    url,
    summary,
    urlLabel = t("Server address"),
    mcp = true,
    onclose,
  }: {
    title?: string;
    token: string;
    /** The MCP endpoint: `<server>/mcp`, or this computer's (or, for a SCIM token, its address). */
    url: string;
    /** "Name · workspace · access · expiry", or null. */
    summary: string | null;
    urlLabel?: string;
    /** Show the MCP client configuration (an agent's token); off for a SCIM token. */
    mcp?: boolean;
    onclose: () => void;
  } = $props();

  const FORMS: { id: SetupForm; label: string; copy: string }[] = [
    { id: "json", label: "MCP JSON", copy: t("Copy JSON") },
    { id: "claude", label: "Claude Code", copy: t("Copy command") },
    { id: "yaml", label: "YAML", copy: t("Copy YAML") },
  ];
  let form = $state<SetupForm>("json");
  /** Which button just copied, for its "Copied" a moment. */
  let copied = $state<string | null>(null);
  let failed = $state(false);
  let timer: ReturnType<typeof setTimeout> | undefined;
  onDestroy(() => clearTimeout(timer));

  // The server's word, so only shown and copied when they're plainly an address and a token.
  const address = $derived(plainAddress(url));
  const secret = $derived(plainToken(token));
  const config = $derived(agentSetup(form, url, token));
  const hint = $derived(
    form === "json"
      ? t("For clients configured with an mcpServers file (Claude Desktop, Cursor, VS Code, Windsurf and others).")
      : form === "claude"
        ? t("Run it in a terminal where Claude Code is installed.")
        : t("For clients configured in YAML, such as Hermes Agent's config.yaml."),
  );

  async function copy(what: string, text: string) {
    try {
      await navigator.clipboard.writeText(text);
      failed = false;
      copied = what;
      clearTimeout(timer);
      timer = setTimeout(() => (copied = null), 2000);
    } catch {
      // The clipboard can be refused (an insecure page, a denied permission): the text is
      // selectable, so say so rather than fail silently.
      failed = true;
    }
  }

  /** Arrow keys move between the formats, as tabs do. */
  function tabKey(e: KeyboardEvent) {
    const i = FORMS.findIndex((f) => f.id === form);
    const next = e.key === "ArrowRight" ? i + 1 : e.key === "ArrowLeft" ? i - 1 : e.key === "Home" ? 0 : e.key === "End" ? FORMS.length - 1 : null;
    if (next === null) return;
    e.preventDefault();
    form = FORMS[(next + FORMS.length) % FORMS.length]!.id;
    (e.currentTarget as HTMLElement).parentElement?.querySelector<HTMLElement>(`[data-form="${form}"]`)?.focus();
  }
</script>

<Modal {title} {onclose} class="token-reveal">
  <div class="modal-body" data-testid="token-reveal">
    <div class="reveal-note" role="note">
      <Icon name="key-round" size={16} />
      <p>
        <strong>{t("Copy this token now.")}</strong>
        {t("It's shown only once: Drusite keeps only a fingerprint of it, so it can't show it again.")}
      </p>
    </div>
    {#if summary}<p class="reveal-summary" data-testid="token-summary">{summary}</p>{/if}

    {#if address === null || secret === null}
      <p class="field-error" role="alert" data-testid="reveal-refused">
        {t("The server sent something that isn't a plain web address and token, so it isn't shown: pasted in a terminal, it could run commands. Ask whoever runs the server.")}
      </p>
    {/if}

    {#if secret !== null}
    <div class="reveal-field">
      <span class="reveal-label" id="reveal-token">{t("Token")}</span>
      <div class="reveal-value">
        <code aria-labelledby="reveal-token" data-testid="token-value">{secret}</code>
        <button class="btn small" onclick={() => copy("token", secret)} data-testid="copy-token" data-autofocus>
          <Icon name={copied === "token" ? "check" : "copy"} size={14} />{copied === "token" ? t("Copied") : t("Copy token")}
        </button>
      </div>
    </div>
    {/if}

    {#if address !== null}
    <div class="reveal-field">
      <span class="reveal-label" id="reveal-url">{urlLabel}</span>
      <div class="reveal-value">
        <code aria-labelledby="reveal-url" data-testid="url-value">{address}</code>
        <button class="btn small" onclick={() => copy("url", address)} data-testid="copy-url">
          <Icon name={copied === "url" ? "check" : "copy"} size={14} />{copied === "url" ? t("Copied") : t("Copy address")}
        </button>
      </div>
    </div>
    {/if}

    {#if mcp && config !== null}
    <div class="reveal-field">
      <span class="reveal-label" id="reveal-config">{t("MCP configuration")}</span>
      <div class="reveal-tabs" role="tablist" aria-labelledby="reveal-config">
        {#each FORMS as f (f.id)}
          <button
            role="tab"
            class="reveal-tab"
            data-form={f.id}
            aria-selected={form === f.id}
            tabindex={form === f.id ? 0 : -1}
            onclick={() => (form = f.id)}
            onkeydown={tabKey}>{f.label}</button
          >
        {/each}
      </div>
      <div class="reveal-config" role="tabpanel" aria-label={FORMS.find((f) => f.id === form)?.label}>
        <pre data-testid="config-value"><code>{config}</code></pre>
        <div class="reveal-config-foot">
          <span class="hint">{hint}</span>
          <button class="btn small" onclick={() => copy("config", config)} data-testid="copy-config">
            <Icon name={copied === "config" ? "check" : "copy"} size={14} />{copied === "config"
              ? t("Copied")
              : FORMS.find((f) => f.id === form)?.copy}
          </button>
        </div>
      </div>
    </div>
    {/if}
    <p class="sr-only" aria-live="polite">{copied ? t("Copied to the clipboard") : ""}</p>
    {#if failed}<p class="field-error" role="alert">{t("The clipboard isn't available here. Select the text and copy it instead.")}</p>{/if}
  </div>
  <div class="modal-foot">
    <button class="btn primary" onclick={onclose} data-testid="reveal-done">{t("Done")}</button>
  </div>
</Modal>

<style>
  :global(.modal.token-reveal) {
    width: min(600px, 100%);
  }

  .reveal-note {
    display: flex;
    align-items: flex-start;
    gap: var(--space-2);
    margin: 0 0 var(--space-3);
    padding: var(--space-2) var(--space-3);
    border-radius: var(--radius-sm);
    background: color-mix(in srgb, var(--warning) 12%, var(--bg-elevated));
    box-shadow: inset 0 0 0 1px color-mix(in srgb, var(--warning) 35%, transparent);
    color: var(--text);
    font-size: var(--text-sm);
    line-height: var(--leading-ui);
  }

  .reveal-note :global(.icon) {
    flex: none;
    margin-top: 2px;
    color: var(--warning);
  }

  .reveal-note p {
    margin: 0;
  }

  .reveal-summary {
    margin: 0 0 var(--space-3);
    color: var(--text-2);
    font-size: var(--text-sm);
    overflow-wrap: anywhere;
  }

  .reveal-field {
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
    margin-top: var(--space-3);
  }

  .reveal-label {
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
    color: var(--text);
  }

  .reveal-value {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    padding: var(--space-1) var(--space-1) var(--space-1) var(--space-3);
    border-radius: var(--radius-sm);
    background: var(--bg-subtle);
    box-shadow: inset 0 0 0 1px var(--border);
  }

  .reveal-value code {
    flex: 1;
    min-width: 0;
    padding: var(--space-1) 0;
    background: none;
    color: var(--text);
    font: 12.5px/1.5 var(--font-mono);
    overflow-wrap: anywhere;
    user-select: all;
  }

  .reveal-value .btn,
  .reveal-config-foot .btn {
    flex: none;
    white-space: nowrap;
  }

  .reveal-tabs {
    display: flex;
    gap: 2px;
    padding: 2px;
    width: fit-content;
    max-width: 100%;
    overflow-x: auto;
    border-radius: var(--radius-sm);
    background: var(--bg-subtle);
    box-shadow: inset 0 0 0 1px var(--border);
  }

  .reveal-tab {
    flex: none;
    padding: var(--space-1) var(--space-3);
    border: 0;
    border-radius: calc(var(--radius-sm) - 2px);
    background: none;
    color: var(--text-2);
    font: inherit;
    font-size: var(--text-sm);
    white-space: nowrap;
    cursor: pointer;
  }

  .reveal-tab:hover {
    color: var(--text);
  }

  .reveal-tab[aria-selected="true"] {
    background: var(--bg-elevated);
    color: var(--text);
    box-shadow: var(--shadow-sm, 0 1px 2px rgb(0 0 0 / 0.08));
    font-weight: var(--weight-medium);
  }

  .reveal-tab:focus-visible {
    outline: 2px solid var(--focus);
    outline-offset: 1px;
  }

  .reveal-config {
    border-radius: var(--radius-sm);
    background: var(--bg-subtle);
    box-shadow: inset 0 0 0 1px var(--border);
  }

  .reveal-config pre {
    margin: 0;
    padding: var(--space-3);
    max-height: 220px;
    overflow: auto;
    font: 12.5px/1.5 var(--font-mono);
    /* Code keeps its indentation: a long line scrolls rather than wrapping to the left edge. */
    white-space: pre;
    user-select: all;
  }

  .reveal-config pre code {
    padding: 0;
    background: none;
    color: var(--text);
    font: inherit;
  }

  .reveal-config-foot {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-2);
    padding: var(--space-2) var(--space-2) var(--space-2) var(--space-3);
    box-shadow: 0 -1px 0 var(--border);
  }

  .reveal-config-foot .hint {
    flex: 1 1 200px;
    font-size: var(--text-xs);
  }

  @media (max-width: 480px) {
    .reveal-value {
      flex-direction: column;
      align-items: stretch;
      padding: var(--space-2);
    }

    .reveal-value .btn {
      align-self: flex-end;
    }
  }
</style>
