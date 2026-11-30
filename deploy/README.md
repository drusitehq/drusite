# Deploying Drusite

The guides for running a server now live in the documentation:
**[Self-hosting](https://pranavajk1.github.io/drusite/self-hosting/)**, from a
[ten-minute quick start](https://pranavajk1.github.io/drusite/self-hosting/quick-start.html) to
production. Their source is in [`docs/self-hosting/`](../docs/self-hosting/README.md).

| Folder | What it is | Guide |
|---|---|---|
| [`compose/`](compose/) | The server, PostgreSQL with pgvector and SeaweedFS, on one machine | [Docker Compose](../docs/self-hosting/docker-compose.md) |
| [`helm/drusite`](helm/drusite) | A Helm chart for the server alone, published to `oci://ghcr.io/pranavajk1/charts/drusite` | [Kubernetes with Helm](../docs/self-hosting/helm.md), [every value](../docs/reference/helm-values.md) |

Every setting is in the [configuration reference](../docs/reference/config.md), generated from the
server's code.
