# Fucina

Editor di codice nativo per Linux, Windows e macOS, scritto in Rust con [GPUI](https://gpui.rs).

## Avvio

Su Fedora servono prima le librerie di sviluppo:

    sudo dnf install wayland-devel libxkbcommon-devel libxkbcommon-x11-devel libxcb-devel fontconfig-devel

Su macOS serve Xcode, su Windows i Build Tools di Visual Studio. Poi:

    cargo run -- percorso/del/progetto
    cargo test --workspace

Su Linux si installa per il proprio utente, con icona e voce nel menu delle applicazioni; il
comando è `fucina`:

    packaging/linux/install.sh

`rust-toolchain.toml` fissa la versione di Rust, che rustup scarica da solo.

Accetta una cartella o un file. Senza argomenti riapre l'ultimo progetto con le sue schede.

## Progetti

File, Nuovo progetto crea una cartella con i file per cominciare: vuoto, Java da solo o con
Maven o Gradle, JavaScript, TypeScript, Angular, Python con pip, uv, Poetry, Pipenv, PDM, Hatch o
conda, Rust. File, Apri progetto apre una cartella esistente.
Le due voci sono anche nel menu del nome del progetto, in alto.

Il file `.devme`, nella cartella del progetto, ne contiene la configurazione e si può condividere
con git. Se manca, Apri progetto riconosce gli strumenti usati e lo crea:

    {
      "name": "negozio",
      "modules": [
        { "type": "maven", "directory": "", "workspace": true },
        { "type": "node", "directory": "frontend", "workspace": false }
      ],
      "configurations": []
    }

I tipi sono `cargo`, `maven`, `gradle`, `java`, `node` e `python`. `workspace` indica un progetto che ne
raccoglie altri, `configurations` le configurazioni di esecuzione. L'editor propone i comandi dei
soli moduli elencati: se aggiungi uno strumento, usa File, Rileva di nuovo il tipo di progetto.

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
| Suggerimenti | ctrl+Spazio | ctrl+Spazio |
| Terminale | alt+F12 | alt+F12 |
| Assistente Claude, modello locale | alt+6, alt+7 | cmd+6, cmd+7 |
| Annulla, ripeti | ctrl+Z, ctrl+shift+Z | cmd+Z, cmd+shift+Z |
| Duplica riga | ctrl+D | cmd+D |
| Elimina riga | ctrl+Y | cmd+backspace |
| Sposta riga | alt+shift+↑, alt+shift+↓ | uguale |
| Nuova riga sotto | shift+Invio | uguale |

## Salvataggio automatico

I file si salvano da soli dopo due secondi di pausa, quando lasci la finestra, prima dei comandi
dei plugin e alla chiusura. Se un altro programma ha cambiato il file, l'editor avvisa e non lo
sovrascrive: decidi tu salvando a mano. I documenti senza nome non si salvano da soli. Si spegne
da Impostazioni, Generale.

## Git

È un plugin incluso e usa il comando `git` installato, con la tua configurazione. I comandi
sono nel menu Git. La barra di stato mostra ramo e modifiche, l'albero colora i file cambiati.

| Azione | Linux e Windows | macOS |
|---|---|---|
| Pannello Commit | alt+0 o ctrl+K | cmd+0 o cmd+K |
| Commit dal pannello | ctrl+Invio | cmd+Invio |
| Cronologia | alt+9 | cmd+9 |
| Push, con conferma | ctrl+shift+K | cmd+shift+K |
| Aggiorna progetto (pull) | ctrl+T | cmd+T |
| Aggiungi file a git | ctrl+alt+A | cmd+alt+A |
| Annulla modifiche (rollback), con conferma | ctrl+alt+Z | cmd+alt+Z |

Il commit prende solo i file spuntati nel pannello, qualunque cosa ci sia in staging. I file
nuovi partono senza spunta. Un clic su un file affianca l'ultimo commit al file attuale, uno su un
commit della cronologia ne mostra il contenuto.

Nel confronto le frecce al centro riportano indietro una modifica alla volta; F7 e shift+F7 passano
alla successiva e alla precedente, Esc chiude.

Un clic su un file in conflitto, o Git, Risolvi conflitti, apre tre colonne: la versione corrente, il
risultato e quella in arrivo. Le modifiche fatte da una parte sola sono già nel risultato. In ogni
conflitto le frecce accettano una parte, o entrambe nell'ordine dei clic, e la matita permette di
scrivere il testo a mano. Applica salva il file e lo segna come risolto; il commit resta da fare.

Il rollback riporta all'ultimo commit un file, una cartella o i file spuntati nel pannello Commit.
I file nuovi non si toccano; quelli solo aggiunti a git escono da git ma restano su disco.

## Cronologia locale

File, Cronologia locale elenca le versioni precedenti del file, anche senza git, e le affianca a
quella attuale: si ripristinano per intero o una modifica alla volta. Si conservano i file di testo a ogni salvataggio (quelli entro
un minuto contano come uno), prima di un rollback o di un'eliminazione e quando cambiano fuori
dall'editor mentre sono aperti. File, Recupera file eliminati ritrova quelli cancellati dall'albero.

Le copie durano 30 giorni, fino a 100 per file, per file sotto i 2 MB. Stanno in `local-history`
nella cartella di configurazione, leggibile solo da te, e comprendono anche file come `.env`: si
spegne da Impostazioni, Generale. Eliminando una cartella, i file ignorati da git non si conservano.

## Clic destro

Editor, campi di testo, albero dei file, schede, righe del pannello Commit e icone dei pannelli
hanno un menu contestuale. Dall'albero si creano, rinominano ed eliminano file e cartelle.
L'eliminazione non passa dal cestino.

## Pannelli

Le icone sui bordi aprono e chiudono i pannelli. Per spostarne uno trascina la sua icona, o la
sua intestazione, a sinistra, a destra o in basso; oppure fai clic destro sull'icona. Il bordo si
trascina per ridimensionarlo. Posizioni, misure e pannelli aperti vengono ricordati. Esc riporta
il cursore dal pannello all'editor.

## Esecuzione

Il selettore nella barra in alto sceglie cosa eseguire. I comandi si riconoscono dai file del
progetto, nella cartella aperta o nelle sue sottocartelle dirette:

| Strumento | Riconosciuto da | Comandi proposti |
|---|---|---|
| Cargo | `Cargo.toml` | `run`, `test` |
| Maven | `pom.xml` | avvio (Spring Boot, Quarkus, exec), `test`, `package`, `clean install` |
| Gradle | `build.gradle`, `settings.gradle`, anche `.kts` | avvio, `test`, `build`, `clean` |
| Java da solo | file `.java` con un `main`, nella cartella o in `src` | `java` sul file |
| npm, pnpm, yarn, bun | `package.json` e il file di lock | gli script, `install` |
| Angular | `angular.json` | `ng serve`, `ng build`, `ng test` |
| TypeScript | `tsconfig.json` | controllo dei tipi |
| pip, uv, Poetry, Pipenv, PDM, Hatch, conda | `requirements.txt`, `pyproject.toml`, file di lock... | `main.py`, Django, pytest, installazione |

### Versioni di Node e di Java

Esegui, Versione di Node e Versione di Java elencano quelle installate e quelle da scaricare. La
scelta finisce in `.devme` (`"node": "24.2.0"`, `"java": "21.0.2"`) e vale per i comandi avviati
dall'editor. Senza una scelta valgono `.nvmrc` e `.node-version`, `.java-version` e `.sdkmanrc`,
cercati dalla cartella del modulo fino alla radice; altrimenti ciò che c'è nel sistema. Se una
versione richiesta manca, l'editor propone di scaricarla invece di usarne un'altra.

Node si installa con [nvm](https://github.com/nvm-sh/nvm), che deve esserci già. I JDK sono Eclipse
Temurin: l'editor ne controlla l'impronta SHA-256 e li mette in `~/.jdks`, come IntelliJ (su macOS in
`~/Library/Java/JavaVirtualMachines`). Riconosce anche quelli di SDKMAN e del sistema. L'elenco dei
download e i JDK si scaricano con `curl`.

`mvnw` e `gradlew` hanno la precedenza sui programmi installati. Con pip le dipendenze vanno in
`.venv`, creato se manca. "File corrente" esegue il file aperto: Python, JavaScript, TypeScript
(serve Node 22.18 o successivo, oppure `tsx`) e Java con un `main`; non i file Java dei progetti Gradle.

Le altre configurazioni (comando, cartella, variabili d'ambiente) si creano con la matita e
finiscono in `.devme`. Quelle del vecchio `.developme/run.json` si leggono finché `.devme` non esiste,
poi vengono copiate lì.

| Azione | Linux e Windows | macOS |
|---|---|---|
| Esegui | shift+F10 | ctrl+R |
| Scegli cosa eseguire | alt+shift+F10 | ctrl+alt+R |
| Ferma; una seconda volta forza | ctrl+F2 | cmd+F2 |
| Pannello Esecuzione | alt+4 | cmd+4 |

L'output non è un terminale: i programmi che chiedono input da tastiera non funzionano. Uscendo
dall'editor, i programmi avviati si fermano.

## Terminale

Il pannello Terminale (alt+F12) apre la shell del sistema nella cartella del progetto, con una scheda
per ogni shell. Dal clic destro su un file o una cartella, "Apri nel terminale" parte da lì.

La freccia accanto alle schede, o Vista → Shell del terminale…, elenca le shell installate: su Linux
e macOS quelle di `/etc/shells` e PowerShell, su Windows PowerShell, Prompt dei comandi, WSL e Git
Bash. La scelta resta per le volte successive, in `settings.json` alla voce `shell`.

Ctrl+lettera va alla shell, quindi si copia e incolla con ctrl+shift+C e ctrl+shift+V (cmd+C e cmd+V
su macOS) o con il clic destro. Shift+PagSu e shift+PagGiù scorrono; con shift si seleziona anche
nei programmi che usano il mouse. Uscendo dal terminale l'editor rilegge i file del progetto.

## Docker

Il pannello Docker (alt+8, cmd+8 su macOS) elenca container e immagini; un clic propone cosa
farne. Se il progetto ha un file Compose compaiono i pulsanti per avviarlo e fermarlo. Usa il
comando `docker` installato e, finché non apri il pannello, non esegue nulla.

## Assistente

Due pannelli di conversazione, a destra. Entrambi vedono il file aperto e la selezione, leggono il
progetto e chiedono il permesso prima di modificare un file o eseguire un comando.

- **Claude** (alt+6) usa il programma `claude` di [Claude Code](https://claude.com/claude-code),
  già installato e con l'accesso fatto. Se il progetto contiene impostazioni proprie di Claude Code,
  che possono eseguire programmi, chiede prima se ti fidi.
- **Modello locale** (alt+7) usa un modello di [Ollama](https://ollama.com) o del server di LM Studio.
  I suoi strumenti per i file non escono dalla cartella del progetto; un comando che permetti può
  invece fare qualsiasi cosa. Prima di ogni modifica il file va nella cronologia locale, se è attiva.
  Servono modelli che sappiano usare gli strumenti: gli altri rispondono soltanto.

L'indirizzo di Ollama viene da `OLLAMA_HOST`. Se avviando Fucina dal menu la variabile non c'è, si
scrive in `settings.json`:

    "plugin_settings": { "local-model": { "ollama": "127.0.0.1:11435" } }

## Completamento

- **Classico**: mentre scrivi compare un elenco con le parole chiave del linguaggio e i nomi presenti
  nei file aperti della stessa estensione. Frecce per scegliere, Invio o Tab per accettare, Esc per
  chiudere. Non conosce i tipi: non sa quali metodi ha un oggetto. Si disattiva in Impostazioni,
  Editor.
- **Con un modello**: quando ti fermi, in grigio compare il seguito proposto da un modello di Ollama,
  da accettare con Tab. È spento finché non scegli un modello con l'azione "Modello locale: scegli chi
  completa il codice…", perché occupa la scheda grafica mentre scrivi. Ne servono di adatti, come
  `qwen2.5-coder` o `codegemma`.

## Colori del codice

Si colorano Rust, JavaScript, TypeScript, Python, Java, Kotlin, Scala, C, C++, C#, Go, Swift, Dart,
PHP, Ruby, shell, Dockerfile, SQL, HTML, XML, CSS, JSON, TOML, YAML e Markdown. L'editor riconosce
la forma delle parole, non il loro significato: non distingue, per esempio, un campo da una variabile.
Oltre i 10 MB il testo resta di un solo colore.

## Impostazioni

Da File, Impostazioni si regolano interfaccia, editor, font, salvataggio, temi, scorciatoie e
plugin attivi. Tutto è in `settings.json`, che si apre da Generale e si applica appena salvato.

## Temi

File → Impostazioni → Temi → Carica tema da file. Un tema è un file JSON come
[`examples/themes/oceano.json`](examples/themes/oceano.json). I colori che non elenchi
vengono dal tema scuro, o da quello chiaro con `"appearance": "light"`.

I due temi inclusi riprendono i colori di IntelliJ IDEA. Il codice usa JetBrains Mono, incluso
nell'app con licenza [OFL](crates/app/assets/JetBrainsMono-OFL.txt); si cambia da Impostazioni, Editor.

Preferenze, temi caricati e sessione stanno nella cartella `developme`, il vecchio nome, dentro quella di
configurazione del sistema (`~/.config` su Linux).

## Struttura

| Crate | Contenuto |
|---|---|
| `crates/core` | Testo, cursore, annulla, file. Nessuna dipendenza dalla UI |
| `crates/plugin-api` | Contratto dei plugin e `PluginHost` |
| `crates/plugins/claude` | Conversazione con Claude Code |
| `crates/plugins/docker` | Container, immagini e Compose |
| `crates/plugins/git` | Integrazione con git |
| `crates/plugins/local-model` | Agente con Ollama e LM Studio, completamento con Ollama |
| `crates/plugins/text-tools` | Plugin di esempio |
| `crates/app` | Finestra, progetto, schede, menu, impostazioni |

## Scrivere un plugin

Un plugin implementa il trait `Plugin`. Riceve una copia del documento e restituisce
azioni; l'editor le controlla e le applica come un solo passo di annullamento.

- `manifest` dichiara nome e comandi, che compaiono da soli nella palette,
  in un menu proprio e tra le scorciatoie.
- `run_command` esegue un comando.
- `on_event` reagisce a apertura, salvataggio imminente e salvataggio avvenuto.
- `panels` nel manifest e `Action::SetPanel` aggiungono pannelli con righe, caselle, un campo
  di testo e pulsanti. `on_panel` riceve i clic.
- `on_response` riceve l'esito di ciò che il plugin ha chiesto: eseguire un programma in
  background, un testo o una scelta dell'utente.
- `PanelContent::chat` mostra una conversazione. `Action::StartProcess` avvia un programma con cui
  dialogare una riga alla volta.
- `on_typing`, se `wants_typing`, propone un testo con `Action::Suggest` quando l'utente smette di
  scrivere.
- `Action::Remember` conserva un valore, che `restore` ridà all'avvio.

Parti da `crates/plugins/text-tools` e registra il plugin in `plugins()`, dentro
`crates/app/src/main.rs`.

Per ora i plugin si compilano insieme all'editor. I dati che scambiano sono già
serializzabili, così un caricatore WASM potrà implementare lo stesso trait.
