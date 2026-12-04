# AGENTS.md

## Containers and health checks

- Every container reaps its children: set `init: true` on every long-running compose service. Why: rr-dev-2 piled up about 450 zombie processes from Node services (4 Dec 2026).
- Health check intervals come from env: `interval: ${HEALTHCHECK_INTERVAL:-30s}`, with a `start_period` and `start_interval: 5s` so first readiness is quick. Testing and staging set `HEALTHCHECK_INTERVAL=5m`. Why: frequent probes starve a small testing server (Rahul, 4 Dec 2026).
