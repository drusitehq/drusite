// SPDX-License-Identifier: AGPL-3.0-or-later

// The languages a code block can be in: what the picker lists, what's stored for each (the name
// a Markdown fence uses), and the other names a fence may give it. The highlighter itself loads
// on its own (`highlight.ts`); this list is small enough to load with the editor.

import { t } from "../lib/i18n/i18n";

export interface Language {
  /** What's stored in the block, and written after the fence in Markdown. */
  id: string;
  label: string;
  /** Other names for it, as fences write them (lower case). */
  aliases: string[];
  /** highlight.js's name for it; none for plain text. */
  hljs: string | null;
}

export const PLAIN = "text";

export const LANGUAGES: Language[] = [
  { id: PLAIN, get label() { return t("Plain text"); }, aliases: ["plain", "plaintext", "txt", "none", "plain text"], hljs: null },
  { id: "bash", label: "Shell", aliases: ["sh", "shell", "zsh", "console", "shellsession", "terminal"], hljs: "bash" },
  { id: "c", label: "C", aliases: ["h"], hljs: "c" },
  { id: "cpp", label: "C++", aliases: ["c++", "cc", "hpp", "cxx"], hljs: "cpp" },
  { id: "css", label: "CSS", aliases: [], hljs: "css" },
  { id: "diff", label: "Diff", aliases: ["patch"], hljs: "diff" },
  { id: "dockerfile", label: "Dockerfile", aliases: ["docker", "containerfile"], hljs: "dockerfile" },
  { id: "go", label: "Go", aliases: ["golang"], hljs: "go" },
  { id: "graphql", label: "GraphQL", aliases: ["gql"], hljs: "graphql" },
  { id: "html", label: "HTML", aliases: ["xml", "svg", "xhtml", "plist"], hljs: "xml" },
  { id: "java", label: "Java", aliases: [], hljs: "java" },
  { id: "javascript", label: "JavaScript", aliases: ["js", "jsx", "mjs", "cjs", "node"], hljs: "javascript" },
  { id: "json", label: "JSON", aliases: ["jsonc", "json5"], hljs: "json" },
  // Notion's equations come in as LaTeX: named, not highlighted.
  { id: "latex", label: "LaTeX", aliases: ["tex", "math"], hljs: null },
  { id: "lua", label: "Lua", aliases: [], hljs: "lua" },
  { id: "makefile", label: "Makefile", aliases: ["make", "mk"], hljs: "makefile" },
  { id: "markdown", label: "Markdown", aliases: ["md", "mdx"], hljs: "markdown" },
  { id: "nginx", label: "Nginx", aliases: ["nginxconf"], hljs: "nginx" },
  { id: "nix", label: "Nix", aliases: [], hljs: "nix" },
  { id: "powershell", label: "PowerShell", aliases: ["ps", "ps1", "pwsh"], hljs: "powershell" },
  { id: "python", label: "Python", aliases: ["py", "python3"], hljs: "python" },
  { id: "ruby", label: "Ruby", aliases: ["rb"], hljs: "ruby" },
  { id: "rust", label: "Rust", aliases: ["rs"], hljs: "rust" },
  { id: "sql", label: "SQL", aliases: ["postgres", "postgresql", "mysql", "sqlite", "psql"], hljs: "sql" },
  { id: "swift", label: "Swift", aliases: [], hljs: "swift" },
  { id: "toml", label: "TOML", aliases: ["ini", "conf", "cfg", "env", "properties"], hljs: "ini" },
  { id: "typescript", label: "TypeScript", aliases: ["ts", "tsx", "mts", "cts"], hljs: "typescript" },
  { id: "yaml", label: "YAML", aliases: ["yml"], hljs: "yaml" },
];

/** The language a block's stored name means: by its id, label or another name for it. */
export function languageOf(name: string): Language | null {
  const n = name.trim().toLowerCase();
  if (n === "") return null;
  return LANGUAGES.find((l) => l.id === n || l.label.toLowerCase() === n || l.aliases.includes(n)) ?? null;
}

/** First words that make a snippet a shell command: `sudo lvextend …` is Shell, not JavaScript. */
const COMMANDS = new Set(
  (
    "sudo su cd ls ll la cp mv rm mkdir rmdir touch cat less more head tail grep egrep rg find xargs sed awk sort uniq wc " +
    "chmod chown chgrp ln echo printf export source alias unalias which whereis man tar gzip gunzip zip unzip curl wget ssh scp " +
    "rsync ping dig nslookup ip ifconfig netstat ss systemctl journalctl service apt apt-get dpkg yum dnf pacman brew snap " +
    "flatpak pip pip3 pipx npm npx pnpm yarn bun deno node cargo rustup go make cmake git gh docker podman kubectl k3s k9s " +
    "helm terraform ansible ansible-playbook vagrant lvextend lvcreate lvs vgs pvs resize2fs xfs_growfs mount umount fdisk " +
    "parted mkfs lsblk blkid df du free top htop ps kill killall pkill nohup crontab openssl gpg ssh-keygen ufw iptables " +
    "nft tailscale wg wg-quick doppler op code open xdg-open defaults launchctl diskutil softwareupdate xcode-select " +
    "xcrun swift python python3 ruby perl php java javac mvn gradle dotnet az aws gcloud flyctl wrangler"
  ).split(" "),
);

/**
 * A guess that needs no highlighter: Shell for a prompt, a shebang or a first word that's a
 * command; JSON for what parses as an object or a list. Null when it can't tell this way.
 */
export function quickGuess(code: string): string | null {
  const text = code.trim();
  if (text === "") return null;
  const first = text.split("\n")[0]!.trim();
  if (/^#!.*\b(ba|z|fi|da)?sh\b/.test(first) || /^[$#] \S/.test(first)) return "bash";
  if (/^[[{]/.test(text)) {
    try {
      JSON.parse(text);
      return "json";
    } catch {
      // Not JSON: the highlighter's guess.
    }
  }
  if (/^(SELECT|INSERT\s+INTO|UPDATE|DELETE\s+FROM|CREATE\s+(TABLE|INDEX|VIEW|DATABASE|ROLE|USER|EXTENSION)|ALTER\s+TABLE|DROP\s+(TABLE|INDEX)|WITH\s+\w+\s+AS)\b/i.test(first)) return "sql";
  const lines = text.split("\n").filter((l) => l.trim() !== "" && !l.trim().startsWith("#"));
  if (/^(diff --git|--- \S|\+\+\+ \S|@@ )/.test(first)) return "diff";
  // YAML: mostly `key: value` and `- item` lines, with no braces or semicolons.
  if (
    lines.length >= 2 &&
    /^(---|[\w.-]+:(\s|$))/.test(lines[0]!.trim()) &&
    lines.every((l) => /^\s*(- |-$|[\w."'/-]+:(\s|$)|---$|\|\s*$)/.test(l) || /^\s{2,}\S/.test(l)) &&
    !/[{};]\s*$/m.test(text)
  )
    return "yaml";
  const word = first.split(/\s+/)[0]!.replace(/^\.\//, "");
  if (COMMANDS.has(word) && !/[;{}]\s*$/.test(first) && !/^\w+\s*=\s*[^=]/.test(first)) return "bash";
  return null;
}
