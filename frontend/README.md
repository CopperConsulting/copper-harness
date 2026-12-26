# Copper Harness frontend

Vue 3 + Vite + TypeScript dashboard for the copper-harness HTTP API:
harness status (doctor), single runs, multi-harness races, JEV routing
recommendations, and run history.

## Develop

```sh
npm install
npm run dev
```

The Vite dev server proxies `/api` to `http://127.0.0.1:8787`, so run the
copper-harness server on that port first.

## Build

```sh
npm run build   # vue-tsc --noEmit && vite build -> dist/
```

## Auth

All `/api/*` endpoints except `/api/health` require
`Authorization: Bearer <token>`. Enter the token in the UI; it is kept in
`sessionStorage` only (cleared when the tab closes) and is never written to
`localStorage`.

The UI intentionally has no `yolo` toggle: it never requests elevated
execution from the API.
