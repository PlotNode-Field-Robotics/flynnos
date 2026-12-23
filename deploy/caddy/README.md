# Caddy: the only door

`Caddyfile.template` is the Portal's front door on ARCADE (Portal Stage 1, M1). It is a template: the host names, upstreams and the DNS token come from the environment, so no real domain, address or token is in this repository.

## What it does

- HTTPS only, with HSTS. Certificates come from the DNS challenge, so nothing is forwarded from the router and nothing is exposed through a public tunnel.
- Three site blocks, one origin each (cookies are not separated by port): the Portal (`PORTAL_HOST`), the files host (`FILES_HOST`, empty until Stage 8) and Vaultwarden (`VAULT_HOST`).
- On the Portal host: `/api/v1`, `/api/ext/v1/*` (the browser extension, F-064.5) and `/events` go to the daemon's loopback listener (`PORTAL_UPSTREAM`, the `[portal] listen` address in `flynnosd.toml`); everything else is the static web app from `/srv/flynnos-portal/current`, precompressed (`.br`, `.gz`, written by `npm run build`), with unknown paths falling back to `index.html`.
- `/hooks/github` (that exact path, every method) goes to PERISCOPE's webhook listener on loopback (`PERISCOPE_HOOK_UPSTREAM`, the `[webhook] listen` address in the periscope config; `127.0.0.1:8790` when unset). There the GitHub signature is the sign-in: only signed posts are taken and everything else gets a bare 404 (FT-181, see `docs/gem/cli/flynnos-periscope_run.md`).
- `/events` is proxied with `flush_interval -1`, so Server-Sent Events are not buffered. Both proxies set `keepalive 5s`, below the daemon's 10 s header-read timeout.
- The build's hashed files are under `/_app/` and have their own handle: immutable caching, and a missing file is a 404, never `index.html`. Any other path with no file extension and no file is the app (a client-side route).
- `/manifest.webmanifest` has its own handle that sends `Content-Type: application/manifest+json` (Caddy knows no type for the extension, so it would send none; FT-478) and `no-cache`.
- The Svelte trial no longer has a route on this host (FT-453): it shared the Portal's origin, and sign-in has shipped. `/trial/` is now just an unknown client-side route. The trial itself was removed from the repository (its last version is `trials/svelte-iphone` at commit 918d01b1e3d5); if it is ever served again, it gets its own host name. A leftover `/srv/flynnos-portal/trial` folder on ARCADE is unused and can be deleted.
- Headers use Caddy's deferred `>` form, so a proxied answer never carries one twice.
- Everything under `/api/v1` is sent `Cache-Control: no-store`, except `/api/v1/blob/*`, where the daemon's own header reaches the browser (thumbnails and PDF pages: `private, max-age=3600`; a download: `private, no-store`) and `no-store` only fills in an answer without one (FT-1476).
- The approval page (`/approve/*`, Portal stage 11) gets its own, stricter rules (`(approve_csp)`: the same as below with `worker-src 'none'`), plus `X-Frame-Options: DENY` and `Cache-Control: no-store`. The service worker never answers for it.
- The admin API is off (`admin off`, FT-1625): it has no sign-in, so any local process could have replaced the configuration through it. So `caddy reload` and `systemctl reload caddy` do not work; a change is applied with a restart (below).
- On `/api/v1` the policy is only a default (`(api_csp)`, Caddy's `?` form): where the daemon sends its own stricter `Content-Security-Policy` (the sandbox on a user file at `/api/v1/blob/*`, the approval answers), that one reaches the browser unchanged (FT-1473).
- The strict page rules are sent on every other Portal response, and on an API answer that brings no policy: `default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self'; manifest-src 'self'; worker-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'`. The web CI serves the built app with exactly this line (it reads it from the template) and fails on any `securitypolicyviolation`.

## Set up on ARCADE

1. Install a Caddy built with the one DNS module (below), as `caddy.service`.
2. Put the variables in a root-only environment file loaded by a systemd drop-in:

   ```
   PORTAL_HOST=...        PORTAL_UPSTREAM=127.0.0.1:PORT   (the [portal] listen address)
   FILES_HOST=...         VAULT_HOST=...    VAULT_UPSTREAM=127.0.0.1:PORT
   PERISCOPE_HOOK_UPSTREAM=127.0.0.1:PORT   (optional; the periscope [webhook] listen address)
   CF_API_TOKEN=...       (a DNS token scoped to the one zone; never written in the repo)
   ```

3. Copy the template to the Caddyfile and check it: `caddy validate --config /etc/caddy/Caddyfile --adapter caddyfile`.
4. The web app is installed by `scripts/arcade-update.sh` into `/srv/flynnos-portal/<build id>/` and the `current` link is flipped, so Caddy needs no reload for an update.

5. In `flynnosd.toml`, list the Portal's public host name so the daemon answers to it: `[portal] hosts = ["<PORTAL_HOST>"]` (names only). The daemon refuses any other `Host` with 421. Caddy's `reverse_proxy` passes the browser's `Host` through unchanged, which is what makes this work; do not add `header_up Host`. `X-Forwarded-Host` is never read.

The existing site uses `auto_https disable_redirects`; the template keeps it.

## Changing the Caddyfile

The admin API is off, so there is no reload. Check the file first (`--envfile` names the root-only environment file, so the variables are set), then restart; the restart drops open connections for a moment:

```sh
sudo caddy validate --envfile <environment file> --config /etc/caddy/Caddyfile --adapter caddyfile
sudo systemctl restart caddy
```

Rolling back is the same: put the old file back and restart.

## Building Caddy with the DNS module

Caddy is built in CI (`.github/workflows/caddy-build.yml`, run by hand) with `xcaddy` and the Cloudflare DNS module, all pinned in that file: Go 1.26.12, xcaddy v0.4.7, Caddy v2.11.9, `caddy-dns/cloudflare` v0.2.4. The result is a static `linux/arm64` binary (`CGO_ENABLED=0`). Only a manual run on `main` is attested, by its own job; verify with the workflow and the ref, then install:

```sh
gh attestation verify caddy-linux-arm64 --repo PlotNode-Field-Robotics/flynnos \
  --signer-workflow PlotNode-Field-Robotics/flynnos/.github/workflows/caddy-build.yml \
  --source-ref refs/heads/main
sudo install -m 0755 caddy-linux-arm64 /usr/bin/caddy
sudo systemctl restart caddy
```

`deploy/caddy/test-routes.sh` runs a Caddy binary against the template on loopback (no certificates) and checks, with curl, that a missing file is a 404, a client-side route is the app, hashed files are immutable, the manifest has its own type, `/trial/` is no longer a separate route, every answer, error pages included, carries the security headers once, a policy the daemon sends on the API arrives unchanged, and no admin API is listening. `caddy-build.yml` runs it on the Caddy it builds.

A Caddy upgrade is a change to the three version lines in the workflow, nothing else.
