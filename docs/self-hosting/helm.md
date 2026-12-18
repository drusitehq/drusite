# Kubernetes with Helm

The chart runs the server alone. Bring PostgreSQL with pgvector and an S3-compatible store: an
operator such as CloudNativePG for the database, and SeaweedFS, MinIO, Garage, Ceph or a cloud
store for files. Every value is explained in [Helm chart values](../reference/helm-values.md).

## Prerequisites

- A Kubernetes cluster, and Helm 3.8 or newer (for OCI charts).
- [PostgreSQL 16+ with pgvector 0.8+](postgres.md), with a database and an ordinary role for
  Drusite.
- [An S3-compatible bucket](storage.md), and credentials for it.
- An Ingress controller (or a Gateway) that passes WebSockets, and a certificate for your host.

## 1. Make the Secret

The chart mounts one Secret's keys as files under `/run/secrets/drusite/`. The default config
reads three:

```bash
kubectl create namespace drusite
kubectl -n drusite create secret generic drusite \
  --from-literal=database-url='postgres://drusite:PASSWORD@postgres.example.test:5432/drusite' \
  --from-literal=s3-secret-access-key='SECRET' \
  --from-literal=master-key="$(docker run --rm ghcr.io/drusitehq/drusite-server:0 keys generate)"
```

Keep a copy of `master-key` outside the cluster: see
[the master key, backups and restore](keys-and-backups.md). If you use External Secrets, Sealed
Secrets or Vault, make the same Secret with those instead.

## 2. Write your values

`values.yaml`:

```yaml
config: |
  public_url = "https://notes.example.com"

  [database]
  url_file = "/run/secrets/drusite/database-url"

  [storage]
  endpoint = "https://s3.example.com"
  bucket = "drusite"
  access_key_id = "drusite"
  secret_access_key_file = "/run/secrets/drusite/s3-secret-access-key"

  [keys]
  source = "file"
  path = "/run/secrets/drusite/master-key"

  [auth.passkeys]
  enabled = true

secret:
  name: drusite

ingress:
  enabled: true
  className: nginx
  host: notes.example.com
  annotations:
    nginx.ingress.kubernetes.io/proxy-body-size: 110m
    nginx.ingress.kubernetes.io/proxy-read-timeout: "3600"
    cert-manager.io/cluster-issuer: letsencrypt
  tls:
    - hosts: [notes.example.com]
      secretName: notes-tls
```

`config` is the whole config file, so add [sign-in methods](sign-in.md), [AI](ai.md) and
anything else from the [configuration reference](../reference/config.md) to it. Values that
change per environment can come from `env` instead (`DRUSITE__AUTH__SELF_SIGNUP`, say).

## 3. Install

```bash
helm install drusite oci://ghcr.io/drusitehq/charts/drusite \
  --version 0.12.4 -n drusite -f values.yaml
kubectl -n drusite rollout status deploy/drusite
```

The pod runs the migrations before it listens; its startup probe allows five minutes for that.
Then make the first account:

```bash
kubectl -n drusite exec deploy/drusite -- drusite-server account create you@example.com
```

## Upgrading

```bash
helm upgrade drusite oci://ghcr.io/drusitehq/charts/drusite \
  --version 0.12.4 -n drusite -f values.yaml
```

The chart's version is the server's: chart 0.12.4 runs server 0.12.4 unless `image.tag` says
otherwise. Read [Upgrading](upgrades.md) before a minor or major version.

## More than one replica

Server pods hold no state, so `replicaCount: 2` or more works behind the Service. Each pod has
its own connection pool (`[database] max_connections`, 16 by default), so size PostgreSQL's
`max_connections` for all of them. Migrations take a lock, so pods starting together don't run
them twice.

## Verify the chart and image

Both are signed with cosign by the workflow that built them:

```bash
cosign verify ghcr.io/drusitehq/charts/drusite:0.12.4 \
  --certificate-identity-regexp '^https://github.com/(drusitehq|pranavajk1)/drusite/\.github/workflows/image\.yml@' \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com
```

[Releases and update channels](releases.md#verifying-what-you-run) has the image's command.
