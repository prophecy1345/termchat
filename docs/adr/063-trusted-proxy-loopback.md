# ADR-063: `--trust-proxy` trusts only a local proxy

Status: **proposed** (2026-12-06), waits for the owner. Русская версия: [063-trusted-proxy-loopback.ru.md](063-trusted-proxy-loopback.ru.md). Answers finding 2 of the security review of 2026-12-06 (`docs/security/review-2026-12-06c.md`). Builds on [ADR-060](060-relay-ingress-budget.md).

## Context

With `--trust-proxy`, the relay takes the client's address from the last entry of `X-Forwarded-For`, from any peer. Per-IP limits (connections, ADR-060 bytes per IP) use that address. If the relay port is reachable directly, anyone can send their own header, pick a new address for every connection and step around every per-IP limit.

The self-host guide and the public relay listen on `127.0.0.1` behind nginx or Caddy, so the port is not reachable from outside and the public relay is not affected. The risk is a self-hoster who adds `--trust-proxy` and also listens on a public address, or whose firewall opens the port.

## Options

1. **Documentation only.** Say that the proxy must set the header and the port must not be reachable directly. Leaves the trap in place.
2. **A list of trusted proxies** (`--trusted-proxy 10.0.0.2`, repeatable). Covers a proxy on another host; one more flag to get wrong.
3. **Loopback only.** `--trust-proxy` reads `X-Forwarded-For` only when the TCP peer is `127.0.0.0/8` or `::1`; from any other peer the header is ignored and the peer's address counts.

## Decision

Option 3, plus the documentation of option 1. Every setup in our guides has the proxy on the same host. A proxy on another host keeps working but counts as one client, which errs on the safe side; option 2 can follow if someone asks for it.

- `client_ip` checks `addr.ip().is_loopback()` before it reads the header. Nothing else changes; the flag keeps its name.
- `docs/self-host.md` (both languages): `--trust-proxy` trusts only a proxy on the same machine; the proxy must set `X-Forwarded-For` itself; keep the relay on `127.0.0.1`.
- The public relay needs no config change (nginx on the same host). The relay is redeployed with the next release.

## Consequences

- A directly reachable relay with `--trust-proxy` can no longer be given fake addresses.
- A proxy on another host loses per-client limits (all its clients share one budget) until a trusted-proxy list exists.
- Test: a header from a loopback peer is used; the same header from a non-loopback peer is ignored.
