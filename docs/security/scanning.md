# Security scanning

What's checked automatically, when, and where to see the results. Most checks live in two
workflows: [`ci.yml`](https://github.com/drusitehq/drusite/blob/main/.github/workflows/ci.yml)
for the supply chain, and
[`security.yml`](https://github.com/drusitehq/drusite/blob/main/.github/workflows/security.yml)
for everything else, which runs the weekly image scan in
[`image-scan.yml`](https://github.com/drusitehq/drusite/blob/main/.github/workflows/image-scan.yml).
The release and Android builds run their own checks, as the table says.

## What runs when

| Check | What it looks at | When | Results |
|---|---|---|---|
| **CodeQL** (static analysis) | The Rust, the TypeScript and JavaScript, and the workflows, with the `security-extended` queries | Every pull request, every push to main | Code scanning |
| **zizmor** | The workflows: injection, token permissions, unpinned actions, cache poisoning | Every pull request, every push to main | Code scanning |
| **gitleaks** (secrets) | A pull request's own commits; the whole history weekly | Every pull request; weekly | The job's log, redacted |
| **Dependency review** | Dependencies a pull request adds or changes: known high or critical vulnerabilities, and licences that don't combine with AGPL-3.0 | Every pull request | The job's summary |
| **cargo deny, cargo vet, cargo audit, npm audit** | The Rust and npm lock files: advisories, licences, audits, sources | Every pull request that changes code, every push to main, and weekly (`ci.yml`) | The job's log |
| **Trivy** | The published server image, `ghcr.io/drusitehq/drusite-server:latest`: its operating system's packages, and secrets or misconfiguration in it (`image-scan.yml`) | Weekly | Code scanning, and the job's summary |
| **Trivy** (release gate) | A release's server image, pushed but not yet tagged (`image.yml`) | Every release, before it is published | The build job's summary; a finding stops the release |
| **Gradle wrapper validation** | The Android project's `gradle-wrapper.jar`, against Gradle's published checksums | Every pull request, every push to main (`ci.yml`, in the `rustfmt` job), so every commit a release builds from | The job's log |
| **OWASP ZAP** (DAST) | A running server (PostgreSQL, an S3 store), through the routes anyone can reach without signing in | Weekly | The job's summary, and the `zap-report` artifact |
| **OpenSSF Scorecard** | The repository's practices: pinning, branch protection, token permissions, reviews | Weekly | Code scanning, and [scorecard.dev](https://scorecard.dev/viewer/?uri=github.com/drusitehq/drusite) |

GitHub's own secret scanning and push protection are on as well: a known kind of token is
refused before it reaches the repository. So are Dependabot alerts (the **Security** tab).

**Dependabot** (`.github/dependabot.yml`) opens one grouped pull request a month each for the
GitHub Actions and the Dockerfile's base images, which are pinned by SHA and digest and so never
move by themselves. Cargo and npm aren't in it: a Cargo bump needs its `cargo vet` exemption moved
in `supply-chain/config.toml`, so those are updated by hand, with CI's advisory checks to say
when.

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
  request is scanned with main's `.gitleaks.toml`, so it can't allow its own finding. That file is
  the only way to allow one: `gitleaks:allow` comments and a `.gitleaksignore` are ignored, on
  pull requests and in the weekly scan.
- **ZAP**: any finding fails the run, except the ones `.github/zap/rules.tsv` accepts, each
  with its reason: `IGNORE` for false positives, `INFO` for known findings still open (kept in
  the report). The routes it scans are in `.github/zap/openapi.yaml`: add a route there when it
  is open to anyone.
- **Trivy**: the run fails on a high or critical vulnerability that has a fixed package. The
  base images are pinned by digest, so rebuilding alone changes nothing: move the digest
  (Dependabot's monthly pull request, or by hand) and release, since `latest` only changes with a
  release. A release can't publish an image with such a finding: `image.yml` scans it first. Ones
  the distribution hasn't fixed yet are left out.
- **RustSec advisories**: an accepted one goes in `deny.toml`, `.cargo/audit.toml` and
  `osv-scanner.toml` (what Scorecard's Vulnerabilities check reads), with the same reason.
- **Dependency review**: its licence list is `deny.toml`'s, in
  `.github/dependency-review-config.yml`; change both together.

## Scorecard findings that are accepted

Dismissed in code scanning as *won't fix*, with the reason:

- **Code-Review** and most of **Branch-Protection** (required approvals, code owner review,
  last-push approval, rules for admins): there is one maintainer, who can't approve their own
  pull requests. Main takes changes only through pull requests with CI passing and signed
  commits, and only admins can update it ("Restrict updates").
- **CII-Best-Practices**: the OpenSSF best-practices badge hasn't been applied for.

**Maintained** clears itself once the repository is 90 days old.

To report a vulnerability you found yourself, see
[SECURITY.md](https://github.com/drusitehq/drusite/blob/main/SECURITY.md).
