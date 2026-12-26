# R36Tools

Desktop application for R36Tools built with **Rust** and **Tauri 2**, using a **TypeScript** and **Vite** frontend.

## Requirements

- [Rust](https://www.rust-lang.org/tools/install)
- [Node.js](https://nodejs.org/) and npm
- System dependencies for Tauri 2 (see the [official guide](https://tauri.app/start/prerequisites/))

## Development

```bash
npm install
npm run tauri dev
```

## Build

```bash
npm run tauri build
```

## Project structure

- `src/` — frontend (HTML, CSS and TypeScript).
- `src-tauri/` — Rust application and Tauri configuration (`tauri.conf.json`, `Cargo.toml`).
- `src-tauri/src/lib.rs` — entry point and Rust commands.
- `src-tauri/src/main.rs` — desktop executable.
