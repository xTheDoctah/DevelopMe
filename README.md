# DevelopMe

Editor di codice nativo per Linux, Windows e macOS, scritto in Rust con [GPUI](https://gpui.rs).

## Avvio

Su Fedora servono prima le librerie di sviluppo:

    sudo dnf install wayland-devel libxkbcommon-devel libxkbcommon-x11-devel libxcb-devel fontconfig-devel

Su macOS serve Xcode, su Windows i Build Tools di Visual Studio. Poi:

    cargo run -- percorso/del/progetto
    cargo test --workspace

`rust-toolchain.toml` fissa la versione di Rust, che rustup scarica da solo.

Accetta una cartella o un file. Senza argomenti riapre l'ultimo progetto con le sue schede.

## Scorciatoie

Seguono la keymap di IntelliJ IDEA. Si cambiano in File → Impostazioni → Scorciatoie.

| Azione | Linux e Windows | macOS |
|---|---|---|
| Nuovo file | alt+Ins | cmd+N |
| Apri file | ctrl+O | cmd+O |
| Salva tutto | ctrl+S | cmd+S |
| Chiudi scheda | ctrl+F4 | cmd+W |
| Scheda precedente, successiva | alt+←, alt+→ | cmd+shift+[, cmd+shift+] |
| Impostazioni | ctrl+alt+S | cmd+, |
| Cerca file e azioni | shift shift | shift shift |
| Trova azione | ctrl+shift+A | cmd+shift+A |
| Mostra o nascondi progetto | alt+1 | cmd+1 |
| Annulla, ripeti | ctrl+Z, ctrl+shift+Z | cmd+Z, cmd+shift+Z |
| Duplica riga | ctrl+D | cmd+D |
| Elimina riga | ctrl+Y | cmd+backspace |
| Sposta riga | alt+shift+↑, alt+shift+↓ | uguale |
| Nuova riga sotto | shift+Invio | uguale |

## Temi

File → Impostazioni → Temi → Carica tema da file. Un tema è un file JSON come
[`examples/themes/oceano.json`](examples/themes/oceano.json). I colori che non elenchi
vengono dal tema scuro, o da quello chiaro con `"appearance": "light"`.

Preferenze, temi caricati e sessione stanno nella cartella `developme` dentro quella di
configurazione del sistema (`~/.config` su Linux).

## Struttura

| Crate | Contenuto |
|---|---|
| `crates/core` | Testo, cursore, annulla, file. Nessuna dipendenza dalla UI |
| `crates/plugin-api` | Contratto dei plugin e `PluginHost` |
| `crates/plugins/text-tools` | Plugin di esempio |
| `crates/app` | Finestra, progetto, schede, menu, impostazioni |

## Scrivere un plugin

Un plugin implementa il trait `Plugin`. Riceve una copia del documento e restituisce
azioni; l'editor le controlla e le applica come un solo passo di annullamento.

- `manifest` dichiara nome e comandi, che compaiono da soli nella palette,
  nel menu Strumenti e tra le scorciatoie.
- `run_command` esegue un comando.
- `on_event` reagisce a apertura, salvataggio imminente e salvataggio avvenuto.

Parti da `crates/plugins/text-tools` e registra il plugin in `plugins()`, dentro
`crates/app/src/main.rs`.

Per ora i plugin si compilano insieme all'editor. I dati che scambiano sono già
serializzabili, così un caricatore WASM potrà implementare lo stesso trait.
