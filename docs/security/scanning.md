# Security scanning

What's checked automatically, when, and where to see the results. The checks live in two
workflows: [`ci.yml`](https://github.com/drusitehq/drusite/blob/main/.github/workflows/ci.yml)
for the supply chain, and
[`security.yml`](https://github.com/drusitehq/drusite/blob/main/.github/workflows/security.yml)
for everything else.

## What runs when

| Check | What it looks at | When | Results |
|---|---|---|---|
| **CodeQL** (static analysis) | The Rust, the TypeScript and JavaScript, and the workflows, with the `security-extended` queries | Every pull request, every push to main | Code scanning |
| **zizmor** | The workflows: injection, token permissions, unpinned actions, cache poisoning | Every pull request, every push to main | Code scanning |
| **gitleaks** (secrets) | A pull request's own commits; the whole history weekly | Every pull request; weekly | The job's log, redacted |
| **Dependency review** | Dependencies a pull request adds or changes: known high or critical vulnerabilities, and licences that don't combine with AGPL-3.0 | Every pull request | The job's summary |
| **cargo deny, cargo vet, cargo audit, npm audit** | The Rust and npm lock files: advisories, licences, audits, sources | Every pull request (`ci.yml`) | The job's log |
| **Trivy** | The published server image, `ghcr.io/drusitehq/drusite-server:latest`: its operating system's packages, and secrets or misconfiguration in it | Weekly | Code scanning, and the job's summary |
| **OWASP ZAP** (DAST) | A running server (PostgreSQL, an S3 store), through the routes anyone can reach without signing in | Weekly | The job's summary, and the `zap-report` artifact |
| **OpenSSF Scorecard** | The repository's practices: pinning, branch protection, token permissions, reviews | Weekly | Code scanning, and [scorecard.dev](https://scorecard.dev/viewer/?uri=github.com/drusitehq/drusite) |

GitHub's own secret scanning and push protection are on as well: a known kind of token is
refused before it reaches the repository.

The weekly checks run on Monday mornings (UTC), and can be started by hand from the Actions tab
(**Security**, **Run workflow**). A pull request that changes one of them runs it too, so a
change to a scan is tried before it merges.

## Where to look

- **Code scanning**: the repository's **Security** tab, **Code scanning**, filtered by tool
  (CodeQL, zizmor, Trivy, Scorecard). A pull request shows the alerts it adds in its checks.
  Alerts are visible to the repository's maintainers.
- **Everything else**: the run's page in the **Actions** tab. ZAP's full report (HTML, Markdown,
  JSON) and the server's log are the run's `zap-report` artifact.

## When something is found

- **A secret**: revoke it first, then remove it. A file that only looks like a secret, such as a
  test fixture, goes in `.gitleaks.toml` with the reason, and only for the rule it trips. A pull
  request is scanned with main's `.gitleaks.toml`, so it can't allow its own finding.
- **ZAP**: any finding fails the run, except the ones `.github/zap/rules.tsv` accepts, each
  with its reason: `IGNORE` for false positives, `INFO` for known findings still open (kept in
  the report). The routes it scans are in `.github/zap/openapi.yaml`: add a route there when it
  is open to anyone.
- **Trivy**: the run fails on a high or critical vulnerability that has a fixed package;
  rebuilding the image picks it up. Ones the distribution hasn't fixed yet are left out.
- **Dependency review**: its licence list is `deny.toml`'s, in
  `.github/dependency-review-config.yml`; change both together.

To report a vulnerability you found yourself, see
[SECURITY.md](https://github.com/drusitehq/drusite/blob/main/SECURITY.md).
