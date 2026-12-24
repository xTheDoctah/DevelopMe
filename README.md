# DevelopMe

Editor di codice nativo per Linux, Windows e macOS, scritto in Rust con [GPUI](https://gpui.rs).

## Avvio

Su Fedora servono prima le librerie di sviluppo:

    sudo dnf install wayland-devel libxkbcommon-devel libxkbcommon-x11-devel libxcb-devel fontconfig-devel

Su macOS serve Xcode, su Windows i Build Tools di Visual Studio. Poi:

    cargo run -- percorso/del/file
    cargo test --workspace

`rust-toolchain.toml` fissa la versione di Rust, che rustup scarica da solo.

## Scorciatoie

Su macOS usa cmd al posto di ctrl.

| Tasti | Azione |
|---|---|
| ctrl+N, ctrl+O | Nuovo, apri |
| ctrl+S, ctrl+shift+S | Salva, salva con nome |
| ctrl+Z, ctrl+shift+Z | Annulla, ripeti |
| ctrl+shift+P | Palette dei comandi |
| ctrl+Q | Esci |

## Struttura

| Crate | Contenuto |
|---|---|
| `crates/core` | Testo, cursore, annulla, file. Nessuna dipendenza dalla UI |
| `crates/plugin-api` | Contratto dei plugin e `PluginHost` |
| `crates/plugins/text-tools` | Plugin di esempio |
| `crates/app` | Finestra, disegno, input |

## Scrivere un plugin

Un plugin implementa il trait `Plugin`. Riceve una copia del documento e restituisce
azioni; l'editor le controlla e le applica come un solo passo di annullamento.

- `manifest` dichiara nome e comandi, che compaiono da soli nella palette.
- `run_command` esegue un comando.
- `on_event` reagisce a apertura, salvataggio imminente e salvataggio avvenuto.

Parti da `crates/plugins/text-tools` e registra il plugin in `plugins()`, dentro
`crates/app/src/main.rs`.

Per ora i plugin si compilano insieme all'editor. I dati che scambiano sono già
serializzabili, così un caricatore WASM potrà implementare lo stesso trait.
