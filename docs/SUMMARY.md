# Summary

[Drusite](README.md)

# Getting started

- [Install the apps](using/install.md)
- [Run a server in ten minutes](self-hosting/quick-start.md)

# Self-hosting: from zero to production

- [Overview and requirements](self-hosting/README.md)
- [Docker Compose](self-hosting/docker-compose.md)
- [Kubernetes with Helm](self-hosting/helm.md)
- [PostgreSQL with pgvector](self-hosting/postgres.md)
- [Object storage: SeaweedFS, MinIO, AWS S3](self-hosting/storage.md)
- [The master key, backups and restore](self-hosting/keys-and-backups.md)
- [Reverse proxies and TLS](self-hosting/reverse-proxy.md)
- [Sign-in methods](self-hosting/sign-in.md)
  - [Single sign-on with OIDC](self-hosting/oidc.md)
  - [Roles from groups](self-hosting/groups.md)
  - [Provisioning with SCIM, and back-channel logout](self-hosting/scim.md)
  - [Accounts, sign-up and invitations](self-hosting/accounts.md)
  - [Email](self-hosting/email.md)
- [AI providers and models](self-hosting/ai.md)
  - [Search by meaning](self-hosting/search.md)
  - [Ask your notes](self-hosting/ask.md)
  - [Meeting transcription](self-hosting/meetings.md)
- [Calendars](self-hosting/calendars.md)
- [Agents and MCP](self-hosting/agents.md)
- [Publish to web](self-hosting/publish.md)
- [The web app](self-hosting/web-app.md)
- [End-to-end encryption: the admin's view](self-hosting/e2ee.md)
- [Logs, metrics and health checks](self-hosting/observability.md)
- [Upgrading](self-hosting/upgrades.md)
- [Releases and update channels](self-hosting/releases.md)
- [Troubleshooting](self-hosting/troubleshooting.md)

# Using Drusite

- [Signing in and devices](using/sign-in.md)
- [Working offline, and on several devices](using/offline.md)
- [Workspaces, roles and sharing](using/workspaces.md)
- [Settings: device, account and server](using/settings.md)
- [Fonts](using/fonts.md)
- [Encrypted workspaces](using/encryption.md)
- [Pages, the outline and version history](using/pages.md)
- [Databases](using/databases.md)
- [The journal](using/journal.md)
- [The canvas](using/canvas.md)
- [Search and Ask](using/search-and-ask.md)
- [Meeting notes](using/meetings.md)
- [Calendars](using/calendars.md)
- [Notifications and running in the background](using/notifications.md)
- [Importing from Notion](using/import.md)
- [Publishing pages](using/publishing.md)
- [Agents and MCP](using/agents.md)
- [The Markdown folder](using/markdown-folder.md)
- [Check for Updates](using/updates.md)
- [Exporting and leaving](using/export.md)

# Reference

- [Configuration](reference/config.md)
- [Command line](reference/cli.md)
  - [drusite-server](reference/cli/drusite-server.md)
- [Helm chart values](reference/helm-values.md)
- [HTTP API](reference/api.md)
- [Architecture](reference/architecture.md)
- [Security model](reference/security.md)
  - [End-to-end encryption design](security/e2ee.md)
  - [For the independent review](security/review.md)
  - [Security scanning](security/scanning.md)

# Project

- [Contributing](project/contributing.md)
- [Keeping these docs current](project/docs.md)
- [Releasing](releasing.md)
- [History: the phase plans](project/history.md)
  - [Phase 7: the browser version](phase7.md)
  - [Phase 8: AI models and meeting notes](phase8.md)
  - [Phase 9: outline, history, workspaces](phase9.md)
  - [Phase 10: canvas and Check for Updates](phase10.md)
  - [Phase 11: end-to-end encryption](phase11.md)
