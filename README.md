# R36Tools

Aplicación de escritorio para R36Tools construida con **Rust** y **Tauri 2**, con un frontend en **TypeScript** y **Vite**.

## Requisitos

- [Rust](https://www.rust-lang.org/tools/install)
- [Node.js](https://nodejs.org/) y npm
- Dependencias del sistema para Tauri 2 (ver la [guía oficial](https://tauri.app/start/prerequisites/))

## Desarrollo

```bash
npm install
npm run tauri dev
```

## Compilación

```bash
npm run tauri build
```

## Estructura del proyecto

- `src/` — frontend (HTML, CSS y TypeScript).
- `src-tauri/` — aplicación Rust y configuración de Tauri (`tauri.conf.json`, `Cargo.toml`).
- `src-tauri/src/lib.rs` — punto de entrada y comandos de Rust.
- `src-tauri/src/main.rs` — ejecutable de escritorio.
