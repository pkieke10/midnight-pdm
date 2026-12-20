# Web UI

The server embeds this React and TypeScript application at `/ui`. The UI uses
Vite, React, Tailwind CSS, and small project-owned components.

## Requirements

- Node.js 20 or newer
- npm

## Development

```bash
npm ci
npm run dev
```

Vite serves the UI locally and proxies `/api` requests to
`http://localhost:8443`.

## Production build

```bash
npm ci
npm run build
```

The build runs TypeScript checks and writes assets to `dist/`. Build the web
UI before `pdm-server` so the server embeds the current files. `dist/`,
`node_modules/`, and TypeScript incremental state are generated and should
not be committed.

Server routes and API calls live in `src/lib/api.ts`; pages live in
`src/pages/`. See [CONTRIBUTING.md](../CONTRIBUTING.md) for repository-wide
development checks.
