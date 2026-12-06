# Remote MCP with OAuth on free infrastructure (research, 2026-12-06)

Status: research only. No decision (F-029: revisit as needs arise). Tracks FT-13.

## Summary
Claude's apps (web, iPhone, Cowork, desktop custom connectors) connect from Anthropic's cloud, so ARCADE needs a public HTTPS address on 443 and an OAuth authorization server that issues tokens only with Flynn's consent.
Cheapest solid design: Cloudflare named Tunnel (free, outbound-only) plus a small Rust authorization server inside FlynnOS. Flynn would need a domain on Cloudflare's free DNS.

## Requirements
- MCP authorization (2026-07-28): Protected Resource Metadata (RFC 9728), AS discovery (RFC 8414 / OIDC), PKCE S256, resource indicators (RFC 8707), audience checks, no token pass-through. CIMD is SHOULD; DCR is deprecated (MAY). AS SHOULD return `iss` (RFC 9207).
- Claude connectors: 401 with `resource_metadata`; exact `resource` match; first `authorization_servers` entry only; CIMD used if `client_id_metadata_document_supported` and `none` auth are advertised, else DCR; callback `https://claude.ai/api/mcp/auth_callback`; rotating refresh tokens, `invalid_grant` when dead; form-urlencoded token endpoint; 10 s timeouts (30 s refresh); traffic from 160.79.104.0/21. Sources: https://modelcontextprotocol.io/specification/2026-07-28/basic/authorization, https://claude.com/docs/connectors/building/authentication.md, https://support.claude.com/en/articles/11175166-custom-connectors

## Exposure
- Cloudflare named Tunnel (free): best; custom hostname, WAF, IP rules, rate limit, Access for the consent page. Quick tunnels lack SSE.
- Tailscale Funnel (free): fallback with no domain; beta, no edge filtering.
- ngrok free: too limited. frp: needs a paid VPS.

## Authorization server options
- Recommended: purpose-built Rust AS in FlynnOS (metadata, authorize, token, revoke, CIMD allowlist, PKCE, resource binding; opaque hashed tokens for instant revocation).
- Self-hosted OSS (Keycloak, Hydra, Zitadel, authentik): heavy or missing DCR/CIMD/RFC 8707.
- Hosted free tiers (WorkOS AuthKit, Clerk mcp-tools 1.0, Auth0, Cloudflare workers-oauth-provider): workable but lock-in; free-tier limits not confirmed.

## Original IsoKron (rafe-walker/IsoKron, archived)
Self-run AS on Node `oidc-provider` + Postgres on Fly; Clerk was only the upstream login. DCR, PKCE S256, RFC 8707 incl. refresh binding, RS256 JWTs, revoke/introspect, 21 scopes mapped per tool, a "propose-only" preset, and a Cowork DCR fix (`refresh_token` in default grant types).
Reusable: scopes per tool, propose-only preset, refresh/resource test cases, the Cowork lesson. Not reusable: the Node/Postgres/Fly stack.

## Design A (recommended if built)
- ARCADE runs `cloudflared` and `flynnos-mcp --http`; one hostname serves `/mcp`, `/.well-known/*`, `/authorize`, `/token`, `/revoke`.
- Cloudflare rules: only 160.79.104.0/21 reaches `/mcp` and `/token`; Access protects `/authorize`; one rate-limit rule.
- Consent needs owner proof outside MCP (passkey or a one-time code shown on ARCADE). Flynn picks agent name, read-only or write, expiry. Without this gate any Claude user could obtain a token.
- CIMD allowlist; DCR off. Access token 1 h; refresh 30 d, rotating. Grant = {agent, read_only, scopes, resource, client}; the token's agent replaces the self-asserted agent header; read_only per token; missing write scope → 403 `insufficient_scope`.
- Revocation via a local `grants` command and RFC 7009; per-token rate limit; every auth event and tool call to I/O TOWER.
- Steps: threat model and decision; RFC 9728 + 401; AS; grant → identity; audit and limits; conformance tests in CI; tunnel and WAF; connector read-only first.
- Flynn's part: domain on Cloudflare DNS, Cloudflare account, owner-proof setup, adding the connector.

## Design B (fallback)
Same AS behind Tailscale Funnel; no edge IP filter, rate limit or Access.
