# Folio

A fast, native Markdown reader with syntax highlighting, Mermaid diagrams, outline navigation, and live reload.

## Download

Prebuilt **Linux** and **Windows** binaries are on the [Releases](https://github.com/djchsu11/folio/releases) page.

- **Linux:** extract `folio-linux-x86_64.tar.gz`, then run `./folio` (or move it onto your `PATH`)
- **Windows:** extract `folio-windows-x86_64.zip` and run `folio.exe`

## Build from source

```bash
cargo build --release
./target/release/folio
```

Or install for the current Linux user (binary + desktop entry + icons):

```bash
./install.sh
```

## Usage

Open a Markdown file or a folder from the UI, or pass a path on the command line:

```bash
folio path/to/notes.md
folio path/to/vault/
```

## Release

Pushing a `v*` tag builds Linux and Windows artifacts and attaches them to the GitHub release.
