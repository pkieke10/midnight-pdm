# Midnight PDM — Web UI

React single-page admin console for the Midnight PDM server. Built with
Vite + React 18 + TypeScript + Tailwind CSS v3.

## Requirements

- Node.js 18+ and npm

## Build

```bash
cd webui
npm install        # installs deps, generates package-lock.json
npm run build      # type-checks (tsc) and outputs to webui/dist/
```

`dist/` contains `index.html` plus hashed assets under `dist/assets/`.
The build uses `base: "/ui/"`, so the app is served at `/ui/` on the
backend host. In development, run:

```bash
npm run dev        # vite dev server on :5173, proxies /api -> http://localhost:8443
```

## Features

- **Login** — username + password or API token (stored in `localStorage` as
  `pdm_token` / `pdm_user`, validated on boot via `GET /api/v1/vaults`).
- **Vaults** — list/create vaults (admin), per-vault client `client.toml`
  setup snippet with copy button.
- **Files** — vault selector, include-deleted toggle, searchable/sortable
  table, row actions: Download (latest), Preview (`/files/preview`, text ≤1 MiB),
  History (version list with per-version downloads).
- **Locks** — active lock table per vault; admins can force-unlock with a
  required reason.
- **Users** (admin) — list/create users; the one-time API token shown after
  creation is displayed in a copyable box.
- **Storage & Backups** (admin) — cached filesystem and vault statistics, snapshot status, backup creation, verification, and dry-run garbage collection. See the [storage and backup guide](../website/docs/storage-backups.md).
- **Account** — profile, change password, generate session tokens.
- **Live updates** — SSE (`/api/v1/changes/stream`) for the selected vault
  invalidates file/lock/version queries on `changed` events.

## Layout

```
webui/
├── index.html
├── package.json
├── tsconfig.json / tsconfig.app.json / tsconfig.node.json
├── vite.config.ts          # base /ui/, outDir dist, /api proxy -> :8443
├── tailwind.config.js / postcss.config.js
├── src/
│   ├── main.tsx / App.tsx / index.css
│   ├── lib/                # api client, auth context, react-query hooks
│   ├── components/ui/      # hand-written shadcn-style primitives
│   └── pages/              # Login, Layout, Vaults, Files, Locks, Users, Storage, Account
└── dist/                   # build output (gitignored)
```
