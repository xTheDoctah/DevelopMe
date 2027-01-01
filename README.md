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

Accetta una cartella o un file. Senza argomenti riapre l'ultimo progetto con le sue schede; se non ce
n'è uno, mostra la schermata iniziale.

## Progetti

La schermata iniziale crea, apre o clona un progetto ed elenca quelli recenti: si cercano scrivendo, si
scelgono con le frecce e Invio. A sinistra ci sono anche Personalizza e Plugin. File, Chiudi progetto
chiude anche i file aperti e ci torna. Per scrivere senza un progetto, l'ingranaggio in basso ha Nuovo
file e Apri file.

File, Clona da Git, GitHub o GitLab usa il comando `git` installato e apre il progetto appena finito.
Accetta un indirizzo HTTPS o SSH e, per GitHub e GitLab, anche `utente/progetto`. L'elenco dei tuoi
repository viene da [`gh`](https://cli.github.com) e [`glab`](https://docs.gitlab.com/cli/): installali ed
esegui una volta `gh auth login` o `glab auth login`. Fucina non conserva password né token: scrive nella
configurazione del progetto scaricato che per quel sito git li chieda a `gh` o `glab`.

File, Nuovo progetto crea un progetto partendo da un generatore o da un modello, e lo apre; File, Apri
progetto apre una cartella esistente. Le due voci sono anche nel menu del nome del progetto, in alto,
come Progetti recenti, che apre di lato quelli già usati.

### Nuovo progetto

A sinistra si sceglie la categoria, a destra le opzioni: nome, posizione, repository git, poi quelle della
categoria. Si vedono solo quelle che c'entrano con le scelte fatte; cambiando categoria e tornando indietro si
ritrovano. Tab e shift+Tab passano da un gruppo all'altro e all'elenco, le frecce cambiano una scelta, lo
spazio un interruttore, Invio crea, Esc annulla o chiude.

| Categoria | Cosa si sceglie | Cosa serve per crearlo |
|---|---|---|
| Java | sistema di build: nessuno, Maven o Gradle, con DSL Groovy o Kotlin; JDK; codice di esempio; nelle impostazioni avanzate gruppo e artefatto | niente |
| Python | pip (venv), uv, Poetry, Pipenv, PDM, Hatch o conda | niente |
| JavaScript, TypeScript | semplice con Node, o con [Vite](https://vite.dev) | niente; con Vite la rete e Node |
| Rust | eseguibile o libreria | niente |
| Progetto vuoto | | niente |
| Spring Boot | Maven o Gradle (Groovy o Kotlin), linguaggio, versione di Spring Boot e di Java, jar o war, gruppo, artefatto, package, dipendenze | la rete |
| Angular | da Angular CLI: fogli di stile, routing, SSR, file per i test; oppure un'app minima | la rete e Node; per quella minima niente |
| React, Vue, Svelte | con Vite: TypeScript o JavaScript; per React anche ESLint | la rete e Node |
| FastAPI | | niente |
| I miei modelli | cartelle salvate da te | niente |

JDK e Node si scelgono in una tendina con le versioni trovate, quella del sistema e, in fondo, "Scarica…" e
"Aggiungi dal disco…" (vedi [Versioni di Java, Node e npm](#versioni-di-java-node-e-npm)). La scelta si scrive
in `.devme`, e il Node scelto è anche quello che crea il progetto. Maven e Gradle devono essere installati.
Per i progetti con Node si usa npm.

Per Spring Boot versioni, opzioni e dipendenze si leggono da [start.spring.io](https://start.spring.io), con
`curl`, quando scegli la categoria. Le dipendenze si cercano scrivendo; quelle che non funzionano con la
versione scelta sono spente e dicono quale serve. Al servizio arrivano solo i valori che vedi nella
finestra, tranne la posizione. La versione di Java proposta è, se possibile, una già installata.

Angular CLI e Vite creano i progetti con i loro programmi ufficiali, `@angular/cli` e `create-vite`, che `npx` scarica
nella versione attuale. La finestra mostra il comando prima di eseguirlo e, mentre lavora, ciò che scrive.
Le dipendenze si installano dopo, nel pannello Esecuzione, se lasci la spunta.

La finestra non scrive mai in una cartella che contiene già qualcosa. Se la rete manca, il servizio rifiuta o
annulli, dice perché, conserva ciò che hai scritto e non lascia file a metà.

"Salva una cartella…" copia una cartella tra i tuoi modelli, in `templates` nella cartella delle
impostazioni, senza i file ignorati da git, i collegamenti e cartelle come `node_modules` e `target`. Si può
indicare un nome da sostituire: nei percorsi e nei file di testo, dove è una parola intera, ogni nuovo
progetto ci mette il proprio, in minuscolo e con i trattini, come `mio-progetto`. Per questo non va bene
per i package di Java.

### Il file `.devme`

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
| Trova nel file | ctrl+F | cmd+F |
| Occorrenza successiva, precedente | F3, shift+F3 | cmd+G, cmd+shift+G |
| Sostituisci nel file | ctrl+R | cmd+R |
| Trova nel progetto | ctrl+shift+F | cmd+shift+F |
| Sostituisci nel progetto | ctrl+shift+R | cmd+shift+R |
| Mostra o nascondi progetto | alt+1 | cmd+1 |
| Suggerimenti | ctrl+Spazio | ctrl+Spazio |
| Terminale | alt+F12 | alt+F12 |
| Cose da fare | alt+5 | cmd+5 |
| Assistente Claude, modello locale | alt+6, alt+7 | cmd+6, cmd+7 |
| Annulla, ripeti | ctrl+Z, ctrl+shift+Z | cmd+Z, cmd+shift+Z |
| Duplica riga | ctrl+D | cmd+D |
| Elimina riga | ctrl+Y | cmd+backspace |
| Sposta riga | alt+shift+↑, alt+shift+↓ | uguale |
| Nuova riga sotto | shift+Invio | uguale |
| Formatta il file | ctrl+alt+L | cmd+alt+L |
| Metti o togli un breakpoint | ctrl+F8 | cmd+F8 |
| Condizione del breakpoint | ctrl+shift+F8 | cmd+shift+F8 |
| Debug, riprendi | shift+F9, F9 | ctrl+D, cmd+alt+R |
| Passo sopra, dentro, fuori | F8, F7, shift+F8 | uguale |

## Cerca e sostituisci

Nel file (ctrl+F) o in tutto il progetto (ctrl+shift+F) si parte dal testo selezionato, se sta su una
riga. Nella barra Invio e shift+Invio vanno avanti e indietro, Esc chiude. La ricerca nel progetto ha una
finestra propria, con l'anteprima del risultato scelto: si sceglie con le frecce o un clic, si apre con
Invio o un doppio clic, Esc torna all'editor. Gli interruttori si combinano:

| | Significato |
|---|---|
| `Aa` | Distingue maiuscole e minuscole |
| `W` | Solo parole intere |
| `.*` | Espressione regolare, con la sintassi del crate [regex](https://docs.rs/regex/latest/regex/#syntax): `^` e `$` valgono per ogni riga. Le corrispondenze vuote, come quelle di `^` da solo, si ignorano |
| `≈` | Approssimata. Non si combina con `.*` |

La ricerca approssimata ignora gli accenti e ammette errori secondo la lunghezza di ciò che cerchi:
nessuno fino a 3 caratteri, uno da 4 a 7, due da 8 in su. È un errore una lettera in più, in meno,
diversa, oppure due vicine scambiate; con `Aa`, anche una maiuscola sbagliata. Se ci sono errori, il testo
trovato deve cominciare e finire con una parola o una parte di un nome (`calcola|Totale`,
`calcola|_|totale`); senza errori può stare ovunque. Non attraversa le righe.

La ricerca nel progetto salta i file ignorati da git, quelli che non sono testo UTF-8 e quelli oltre i
2 MB, e mostra i primi 5000 risultati, avvisando se ce ne sono altri. Dei file aperti e non salvati
guarda il testo nell'editor. Se poi i file cambiano, ctrl+shift+F dall'editor cerca di nuovo.

Per sostituire, ctrl+R o ctrl+shift+R. Con `.*` valgono `$1`, `${nome}` e `$$`; altrimenti il testo è
letterale. "Sostituisci tutto" nel file si annulla in un passo. Nel progetto si sostituisce una
occorrenza, un file o tutto: in questo caso l'editor conta prima ogni occorrenza, anche oltre quelle
mostrate, e chiede conferma; con `≈` elenca i testi diversi che cambierebbero. I file aperti cambiano
nell'editor, dove si può annullare; gli altri sul disco, dopo averne messo una copia nella cronologia
locale. Un file cambiato nel frattempo si salta, e l'editor lo dice.

## Formattazione

"Formatta il file" (ctrl+alt+L), anche nel menu Modifica e nel clic destro, usa il formattatore già
installato, con la configurazione del progetto:

| File | Programma | Solo la selezione |
|---|---|---|
| Rust | `rustfmt`, con l'edizione di `Cargo.toml` | no |
| JavaScript, TypeScript, JSON | `prettier` | sì |
| HTML, Vue, CSS, SCSS, Less, YAML, Markdown | `prettier` | no |
| Python | `ruff` o `black`: quello configurato nel progetto, altrimenti il primo installato | sì |
| Go | `gofmt` | no |
| C, C++ | `clang-format` | sì |
| Java | `google-java-format` | sì |
| Shell (`.sh`, `.bash`) | `shfmt` | no |

Con una selezione formatta le istruzioni o le righe che la contengono; dove non si può, lo dice e non
cambia nulla. Senza Prettier i file `.json` li rientra l'editor, che lascia com'erano ordine delle
chiavi, numeri e testi.

Prettier, `ruff` e `black` si cercano prima nel progetto (`node_modules/.bin`, `.venv`, `venv`), poi nel
sistema. Fucina non scarica nulla: se il programma manca, dice quale serve. Prettier usa la versione di
Node del progetto.

I programmi che stanno nel progetto si eseguono solo se ti fidi del progetto: è la stessa scelta
dell'[analisi del codice](#analisi-del-codice), e si cambia con «Attiva o disattiva l'analisi del
codice», nel menu Modifica. Senza fiducia si usa il formattatore di sistema, e l'editor lo dice; se
c'è solo quello del progetto non formatta. Non formatta nemmeno quando la configurazione del progetto
farebbe eseguire codice suo al programma di sistema: una configurazione di Prettier scritta in
JavaScript o che nomina plugin o un'altra configurazione da caricare, o un `rust-toolchain.toml` con
`path`. La prima volta Fucina chiede se fidarsi. I file fuori dal progetto aperto si formattano solo
con i programmi di sistema.

Il programma riceve il testo dell'editor, anche se non è salvato, e il file sul disco non cambia finché
non salvi. Il risultato si annulla in un passo. Se il programma dà un errore, non finisce in 10 secondi
o intanto scrivi, il testo resta com'è.

In Impostazioni, Generale si può attivare **Formatta al salvataggio**. È spento perché può eseguire
programmi contenuti nel progetto. Vale quando salvi tu, non per il salvataggio automatico né per quello
proposto alla chiusura. Se la formattazione non riesce entro 5 secondi, il file si salva com'è e l'editor
dice perché.

## Salvataggio automatico

I file si salvano da soli dopo due secondi di pausa, quando lasci la finestra, prima dei comandi
dei plugin e alla chiusura. Se un altro programma ha cambiato il file, l'editor avvisa e non lo
sovrascrive: decidi tu salvando a mano. I documenti senza nome non si salvano da soli. Si spegne
da Impostazioni, Generale.

Anche salvando a mano, se il file sul disco è cambiato dopo l'ultima lettura Fucina chiede prima
di sovrascriverlo, una volta sola per tutti i file di «Salva tutto» o di una chiusura. Se confermi,
la versione che c'era sul disco resta nella [cronologia locale](#cronologia-locale), se è attiva: la
domanda dice quali file non può conservare, perché troppo grandi o non di testo, e se non riesce a
conservarne uno Fucina lo chiede di nuovo prima di scrivere. Se annulli non si scrive niente, il
documento resta modificato e la chiusura si ferma.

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

### Versioni di Java, Node e npm

Impostazioni, SDK (o Esegui, Gestisci le versioni) elenca JDK, Node e npm con versione, provenienza e
percorso, e dice qual è la predefinita e quale usa il progetto. Da lì si scaricano, si aggiungono dal disco,
si impostano come predefinite e si tolgono. Si cancella dal disco, dopo conferma, solo ciò che ha scaricato
Fucina; di quelle aggiunte a mano si toglie la voce, quelle di nvm, SDKMAN e sistema non si toccano. Si usa
anche da tastiera: Tab, frecce, Invio per la predefinita, Canc per togliere.

Esegui, Versione di Java, di Node o di npm sceglie quella del progetto. Vale la prima che c'è tra:

1. la scelta in `.devme` (`"node": "24.2.0"`, `"java": "21.0.2"`, `"npm": "10.9.2"`); se due JDK hanno la
   stessa versione, anche il distributore: `"corretto-21.0.2"`;
2. `.nvmrc` e `.node-version`, `.java-version` e `.sdkmanrc`, cercati dalla cartella del modulo fino alla
   radice;
3. la predefinita;
4. ciò che c'è nel sistema.

Se una versione richiesta manca, l'editor propone di scaricarla invece di usarne un'altra. Il Node
del sistema, quello che si trova nel `PATH`, conta come installato quando è la versione richiesta.
`lts/*` e i nomi delle serie, come `lts/iron`, si capiscono anche senza nvm: fino a Node 24 dal
nome, per le versioni successive vale come LTS ogni numero pari, anche nei mesi in cui non lo è ancora.

| Cosa si scarica | Da dove | Dove va |
|---|---|---|
| JDK | [Eclipse Temurin](https://adoptium.net), [Amazon Corretto](https://aws.amazon.com/corretto/), [Azul Zulu](https://www.azul.com/downloads/) | `~/.jdks`, come IntelliJ (su macOS `~/Library/Java/JavaVirtualMachines`), o dove vuoi |
| Node | [nodejs.org](https://nodejs.org) | la cartella dei dati di Fucina, o dove vuoi |
| npm | [registry.npmjs.org](https://registry.npmjs.org) | la cartella dei dati di Fucina, mai tra i pacchetti globali |

La rete si usa solo quando apri "Scarica…". Ogni archivio si controlla con l'impronta pubblicata dalla
fonte e si estrae accanto alla destinazione: se annulli o qualcosa non va, non resta niente. nvm non serve,
ma le sue versioni si riconoscono, come i JDK di SDKMAN e del sistema. Se non scegli una versione di npm vale
quella inclusa in Node; Fucina non controlla che le due vadano d'accordo. I download usano `curl` e `tar`.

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
| Debug | shift+F9 | ctrl+D |
| Pannello Esecuzione | alt+4 | cmd+4 |

L'output non è un terminale: i programmi che chiedono input da tastiera non funzionano, se non con
[Debug nel terminale](#input-da-tastiera). Uscendo
dall'editor, i programmi avviati si fermano.

## Debug

Debug (shift+F9, ctrl+D su macOS), anche nel menu Esegui e accanto a Esegui nella barra in alto, avvia
con il debugger la configurazione selezionata, dopo aver salvato i file. «Scegli cosa eseguire» elenca
anche le altre che si possono avviare così. Un programma nativo va compilato prima. Con "File corrente"
un file Python, JavaScript, TypeScript, o Java con un `main`, parte in debug senza una configurazione; gli
altri linguaggi la richiedono.

Fucina usa un debugger già installato e, se manca, dice come averlo. Fa eccezione js-debug, che dopo la
tua conferma scarica da sé:

| Programma | Debugger |
|---|---|
| Python | `debugpy`, nell'ambiente del progetto |
| Node: JavaScript e TypeScript | [js-debug](https://github.com/microsoft/vscode-js-debug) di Microsoft, da Node 20.6 |
| Pagine web, come Angular | js-debug, con il Chrome, Chromium o Edge installato |
| Nativo: C, C++, Rust... | `gdb` 14 o successivo, compilato con Python, oppure `lldb-dap` |
| Java | nessuno: basta il JDK, nella versione scelta dal progetto |

js-debug è quello di Visual Studio Code: 1,3 MB da GitHub, scaricati con `curl` in `developme/js-debug`
nella tua cartella dei dati. La versione è fissata e se ne controlla l'impronta SHA-256. Per Node vale la
versione scelta dal progetto. I file TypeScript partono come con "File corrente", con `tsx` se è nel
progetto o con Node 22.18 o successivo. Se invece il progetto si compila con le source map, il programma
da indicare è quello prodotto, per esempio `dist/main.js`, e i breakpoint restano nei `.ts`.

js-debug fa eseguire codice a chi gli si collega, senza chiedere una password. Su Linux e macOS Fucina lo
fa ascoltare su un socket in una cartella temporanea che solo il tuo utente può aprire. Su Windows
ascolta su una porta di questo computer, non raggiungibile dalla rete ma aperta a tutti i suoi programmi
e utenti finché dura la sessione: non usare il debug di Node o del browser su un computer condiviso con
persone di cui non ti fidi.

Quando il programma si ferma, l'editor apre il file ed evidenzia la riga. Il pannello Debug mostra:

- lo stack, e i thread e i processi fermi se sono più d'uno: un clic va alla riga e mostra le variabili di
  quel punto. Dei thread se ne vedono fino a 50, sempre con quello scelto, e si legge quanti ne mancano;
- le variabili, che si aprono con un clic. Dei contenuti molto lunghi si vedono i primi 1000 elementi;
- il campo Valuta: Invio calcola l'espressione nel punto scelto e ne mette il valore sopra le variabili.
  Il + accanto, o ctrl+Invio (cmd+Invio su macOS), la aggiunge alle espressioni osservate;
- le espressioni osservate, in cima alle variabili, ricalcolate a ogni stop e quando si sceglie un altro
  punto dello stack. Restano nel pannello finché non si tolgono, anche senza un programma in debug;
- i breakpoint del progetto, anche senza un programma in debug;
- l'output del programma.

| Azione | Linux e Windows | macOS |
|---|---|---|
| Riprendi | F9 | cmd+alt+R |
| Passo sopra | F8 | F8 |
| Passo dentro | F7 | F7 |
| Esci dalla funzione | shift+F8 | shift+F8 |
| Ferma | ctrl+F2 | cmd+F2 |

Dal clic destro su una variabile si modifica il suo valore, si copia o la si osserva. Il nuovo valore è
un'espressione nel linguaggio del programma; dopo, il pannello rilegge le variabili e le espressioni
osservate. Se il debugger non lo prevede, la voce è spenta. gdb non cambia da lì gli elementi di un array:
si può osservare `v[1]` e modificare quello.

Fucina ricorda le espressioni osservate di ogni progetto in `watches.json`, nella tua cartella di
configurazione. Si calcolano a ogni stop: una che cambia qualcosa, come `n++`, lo cambia ogni volta.

Pausa è nel menu Esegui e nel pannello. Ferma chiude subito il programma in debug, o si scollega se era
[già avviato](#programmi-già-avviati); se intanto ne gira un altro nel pannello Esecuzione, serve
premerlo di nuovo. C'è una sessione per volta, che finisce anche chiudendo il progetto o la finestra.

Il programma si ferma anche sulle eccezioni che il debugger segue da sé, come quelle di Python e di Java
che nessuno gestisce. Con Python e Node si seguono anche i processi figli dei programmi avviati da Fucina,
che fanno parte della stessa sessione: hanno gli stessi breakpoint e Ferma li chiude tutti.

### Configurazioni di debug

Alcuni comandi riconosciuti nel progetto si possono già esaminare, senza configurare nulla: l'avvio di
Spring Boot in Java, la classe principale scritta in `pom.xml` o `build.gradle`, un file `.java` da solo,
`main.py` e `app.py`, gli script `node file.js` e i server di `ng serve` e `vite`. Per gli altri serve una
configurazione.

Il debugger non passa dalla shell e non usa il comando della configurazione: nella finestra delle
configurazioni, alla voce Debug, si scelgono Python, Programma nativo, Java, Node o Browser, il
programma, relativo alla cartella della configurazione, e gli argomenti, uno per riga. In `.devme`:

    "debug": {"type": "python", "program": "main.py", "arguments": ["--porta", "8000"]}

`type` è `python`, `native`, `java`, `node` o `browser`. Cartella e variabili d'ambiente sono quelle della
configurazione.

Con Python si può esaminare un modulo, come con `python -m`: in `program` va il suo nome e si aggiunge
`"module": true`.

    "debug": {"type": "python", "program": "uvicorn", "arguments": ["app:app"], "module": true}

### Java

Il programma è un file `.java` oppure una classe principale, come `it.prova.Main`:

    "debug": {"type": "java", "program": "it.prova.Main", "arguments": []}

Fucina compila prima di ogni avvio:

- in un progetto Maven o Gradle con il suo strumento, compreso il wrapper, che dà anche il classpath.
  Valgono i sorgenti in `src/main`, non i test. Maven deve lasciare le classi in `target/classes`;
- altrimenti con `javac`, in una cartella temporanea, il file e le classi che usa.

Con il campo Classpath (`"classpath": ["out", "lib/*"]`, relativo alla cartella) una classe si avvia così
com'è, già compilata da te. Senza `-g` si vedono righe, campi e `this`, ma non le variabili locali. Un
classpath troppo lungo per la riga di comando, come succede su Windows, passa da un file temporaneo: serve
Java 9 o successivo.

I passi non entrano nelle classi del JDK. Un breakpoint resta nell'elenco di quelli non accettati finché la
sua classe non viene caricata. Delle collezioni più comuni si vedono gli elementi.

Valuta capisce nomi, campi, indici degli array, letterali e operatori. Non chiama metodi: le stringhe si
confrontano con `==`, che qui guarda il contenuto. Le eccezioni raccolte da altri, come quelle nei compiti di
un `ExecutorService` o in un thread virtuale, non fermano il programma. Si possono modificare variabili,
campi ed elementi degli array, non quelli delle collezioni.

### Pagine web

Con il tipo Browser si esamina una pagina in un browser: i breakpoint si mettono nei `.ts`, prima o dopo
aver caricato la pagina, e restano validi quando la si ricarica. I messaggi della console vanno nel
pannello Debug. Per i progetti Angular e Vite la configurazione che avvia `ng serve` o `vite` è già pronta,
con la porta scritta in `angular.json`, in `vite.config` o nello script.

    "debug": {"type": "browser", "program": "http://localhost:4200", "arguments": []}

`program` è l'indirizzo, che vuoto vale `http://localhost:4200`. Se non risponde nessuno, Fucina avvia il
comando della configurazione nel pannello Esecuzione e lo aspetta fino a tre minuti; Ferma chiude il
browser e anche quel server. Un server che era già in esecuzione, invece, si usa e si lascia com'è.
`arguments` sono altri argomenti per il browser: con un certificato fatto in casa serve
`--ignore-certificate-errors`. La cartella web (`"webRoot"`) serve solo se i percorsi delle source map non
partono dalla cartella della configurazione.

Il browser è quello installato: Fucina non ne contiene e non ne scarica. Parte con un profilo temporaneo,
senza i tuoi dati, cancellato alla fine. Se sta in una cartella insolita lo si indica con `CHROME_PATH`
tra le variabili d'ambiente. Quelli installati come snap o flatpak non sono previsti, e nemmeno Firefox e
Safari.

### Input da tastiera

L'output va nel pannello Debug, dove il programma non può leggere la tastiera. Alla voce "Input e output
del programma" si può scegliere il terminale (`"terminal": true`): il programma parte in una scheda del
pannello Terminale, che si apre da sola, e quando si ferma torna in vista il pannello Debug. Alla fine la
scheda resta da leggere, fino all'avvio successivo della stessa configurazione; chiuderla mentre il
programma gira ferma il debug. Vale per Python, per Node e, su Linux e macOS, per i programmi
nativi.

### Programmi già avviati

Esegui, Collega il debugger a un processo… elenca i processi dell'utente, da cercare per numero, nome o
comando. A quelli di Python si collega `debugpy`, che deve essere nell'ambiente del progetto, agli altri
`gdb` o `lldb-dap`. Il programma continua a girare finché non incontra un breakpoint o premi Pausa.

Un programma Python può anche aspettare a un indirizzo, su un altro computer o in un contenitore, avviato
con `python -m debugpy --listen 5678 main.py`. Nella configurazione si sceglie Programma in ascolto e si
scrive `computer:porta`; se i sorgenti là sono in un'altra cartella, si indicano le due corrispondenti. Il
comando può restare vuoto. In `.devme`:

    "debug": {"type": "python", "program": "server:5678", "arguments": [],
              "attach": {"local": "src", "remote": "/app"}}

`debugpy` non chiede una password e chi si collega può eseguire codice: su una rete non fidata fallo
ascoltare solo su `localhost` e passa da un tunnel SSH.

Ferma, la chiusura del progetto e quella della finestra scollegano il debugger e lasciano il programma in
esecuzione. Se il sistema vieta il collegamento, come fanno alcune distribuzioni Linux con
`kernel.yama.ptrace_scope`, Fucina dice perché e cosa si può fare, senza cambiare nulla.

### Breakpoint

Un clic a sinistra dei numeri di riga mette un breakpoint, un altro lo toglie; alt+clic lo disattiva
senza toglierlo e ne resta il contorno. Da tastiera, ctrl+F8 (cmd+F8 su macOS) o Esegui, Metti o togli
un breakpoint, sulla riga del cursore. Si possono cambiare anche mentre il programma gira.

Dal clic destro nello stesso punto si attiva, si disattiva, si toglie o gli si dà una condizione, come
`i == 3`: il programma si ferma solo quando è vera. Da tastiera, ctrl+shift+F8 (cmd+shift+F8 su macOS). Nel
margine un breakpoint con condizione ha due lineette al centro.

La condizione è un'espressione nel linguaggio del programma. Se è sbagliata, Fucina lo scrive nella barra di
stato, nell'output e accanto al breakpoint nel pannello Debug: gdb lo scopre appena carica il programma, o
quando la calcola; debugpy solo quando la calcola, e allora il programma si ferma lì. Con Java gli errori
di sintassi si vedono subito, gli altri quando la calcola, fermandosi. In C `i = 3` è una condizione valida,
che cambia `i`. Se un debugger non prevede le condizioni, quei breakpoint non gli
vengono mandati e Fucina lo dice.

Il pannello Debug elenca i breakpoint con la condizione e, durante una sessione, il motivo per cui il
debugger non ne ha accettato uno. Un clic porta alla riga, il pallino attiva o disattiva, la × toglie.

I breakpoint seguono la loro riga mentre scrivi, spariscono se la elimini e tornano se annulli. Chiudendo un
file senza salvarlo tornano dov'erano nel file. Fucina li ricorda per ogni
progetto in `breakpoints.json`, nella tua cartella di configurazione e non nel progetto. Un documento va
prima salvato in un file.

## Terminale

Il pannello Terminale (alt+F12) apre la shell del sistema nella cartella del progetto, con una scheda
per ogni shell, più quelle dei programmi in debug avviati qui. Dal clic destro su un file o una cartella,
"Apri nel terminale" parte da lì.

La freccia accanto alle schede, o Vista → Shell del terminale…, elenca le shell installate: su Linux
e macOS quelle di `/etc/shells` e PowerShell, su Windows PowerShell, Prompt dei comandi, WSL e Git
Bash. La scelta resta per le volte successive, in `settings.json` alla voce `shell`.

Ctrl+lettera va alla shell, quindi si copia e incolla con ctrl+shift+C e ctrl+shift+V (cmd+C e cmd+V
su macOS) o con il clic destro. Shift+PagSu e shift+PagGiù scorrono; con shift si seleziona anche
nei programmi che usano il mouse. Uscendo dal terminale l'editor rilegge i file del progetto.

## Docker

Il pannello Docker (alt+8, cmd+8 su macOS) elenca container e immagini; un clic propone cosa
farne. Se il progetto ha un file Compose compaiono i pulsanti per avviarlo e fermarlo. Usa il
comando `docker` installato e, finché non apri il pannello, non esegue nulla. I comandi sono anche
nel menu Docker.

I menu Git e Docker ci sono solo se il plugin è attivo. Nella finestra stretta, quelli che non ci
stanno si aprono da ».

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

## Cose da fare

Il plugin NeverLostAgain (alt+5, cmd+5 su macOS) mostra le voci di `TODO.md`, nella cartella del
progetto. In alto c'è il riepilogo: percentuale completata, voci fatte, in corso e da fare. Lo stesso
conto compare nella barra di stato.

- **Genera con l'AI** fa scrivere il file all'assistente, a partire dal progetto e da ciò che scrivi
  nel campo. Se il file c'è già, lo aggiorna.
- **Un clic su una voce** la affida all'assistente, con le righe rientrate sotto di lei, e la segna in
  corso. Su una voce già fatta chiede prima conferma.
- **Affida a** sceglie tra Claude e il modello locale. Lavorano su una voce alla volta.

Lo stato sta nel file: `- [ ]` da fare, `- [~]` in corso, `- [x]` fatta. È l'assistente a segnare le voci
finite; una che resta in corso si riprende con un altro clic. Il riepilogo si aggiorna quando
l'assistente finisce di rispondere, quando salvi il file o torni alla finestra.

## Completamento

- **Classico**: mentre scrivi compare un elenco con le parole chiave del linguaggio e i nomi presenti
  nei file aperti della stessa estensione. Frecce per scegliere, Invio o Tab per accettare, Esc per
  chiudere. Non conosce i tipi: non sa quali metodi ha un oggetto. Si disattiva in Impostazioni,
  Editor.
- **Con un modello**: quando ti fermi, in grigio compare il seguito proposto da un modello di Ollama,
  da accettare con Tab. È spento finché non scegli un modello con l'azione "Modello locale: scegli chi
  completa il codice…", perché occupa la scheda grafica mentre scrivi. Ne servono di adatti, come
  `qwen2.5-coder` o `codegemma`.

## Analisi del codice

Nei file TypeScript e JavaScript di un progetto Fucina segnala errori e avvisi mentre scrivi, e
suggerisce membri, funzioni e tipi aggiungendo da solo l'import che serve. F2 e Maiusc+F2 vanno al
problema successivo e precedente; la barra di stato li conta.

Il lavoro lo fa un server del linguaggio, che Fucina cerca ma non include:

- da TypeScript 7 è già dentro il pacchetto `typescript` del progetto;
- per le versioni precedenti serve `typescript-language-server`. Se manca, un clic su «server
  assente» nella barra di stato propone di installarlo.

Il server esegue programmi che stanno nella cartella del progetto, quindi la prima volta Fucina
chiede il permesso. La scelta resta nella tua cartella di configurazione, non nel progetto, e si
cambia con «Attiva o disattiva l'analisi del codice», nel menu Modifica. Vale anche per il
[formattatore](#formattazione) installato nel progetto.

Se cambi file fuori dall'editor, per esempio con `git` o `npm install`, i risultati possono restare
indietro: usa «Riavvia l'analisi del codice». I file oltre 2 MB non vengono analizzati.

## Colori del codice

Si colorano Rust, JavaScript, TypeScript, Python, Java, Kotlin, Scala, C, C++, C#, Go, Swift, Dart,
PHP, Ruby, shell, Dockerfile, SQL, HTML, XML, CSS, JSON, TOML, YAML e Markdown. L'editor riconosce
la forma delle parole, non il loro significato: non distingue, per esempio, un campo da una variabile.
Oltre i 10 MB il testo resta di un solo colore.

## Impostazioni

Da File, Impostazioni si regolano interfaccia, editor, font, salvataggio, temi, scorciatoie e
plugin attivi. Tutto è in `settings.json`, che si apre da Generale e si applica appena salvato.

## Plugin esterni

Oltre ai plugin inclusi se ne possono installare altri, senza ricompilare Fucina. Un plugin esterno è
un solo file `.wasm`, uguale su Linux, Windows e macOS. Da Impostazioni, Plugin:

- **Installa da file…** mostra nome, versione e permessi, e installa solo se accetti. Un file con
  l'identificatore di un plugin già installato lo aggiorna; i permessi in più sono segnati come nuovi.
- La casella attiva e disattiva, **Rimuovi** cancella il plugin e ciò che aveva memorizzato.

Tutto vale subito, senza riavviare. Per i plugin inclusi la casella vale invece dal prossimo avvio.

Un plugin esterno è scritto da terzi e gira isolato: non può usare file, rete, programmi o variabili
d'ambiente. Riceve sempre il testo del documento aperto e può mostrare messaggi e pannelli. Il resto
lo chiede all'editor, che lo rifiuta se il permesso non è tra quelli accettati:

| Permesso | Cosa consente |
|---|---|
| Leggere i file del progetto | Tutti, anche quelli nascosti come `.env`; non quelli fuori |
| Modificare il documento aperto | Anche mentre si salva, e anche se sta fuori dal progetto |
| Scrivere i file del progetto | Crearli e sostituirli, tranne quelli nascosti come `.git`, che possono far eseguire programmi |
| Affidare compiti agli assistenti | Scrivere a Claude o al modello locale al posto tuo |
| Eseguire programmi | **Qualsiasi cosa**: un programma non ha nessuno di questi limiti |

I file stanno in `plugins`, nella cartella di configurazione. Il consenso vale per il file che hai
accettato: se cambia, o se ne metti uno a mano, non parte finché non lo controlli e lo accetti dalle
Impostazioni. Un plugin che va in errore, non risponde entro due secondi o supera 128 MB di memoria si
ferma e l'editor continua; si riattiva dalla casella. Oltre i 4 MB il documento non viene passato ai
plugin esterni.

## Temi

File → Impostazioni → Temi → Carica tema da file. Un tema è un file JSON come
[`examples/themes/oceano.json`](examples/themes/oceano.json). I colori che non elenchi
vengono dal tema scuro, o da quello chiaro con `"appearance": "light"`. Nella stessa cartella ci sono
anche [`darcula.json`](examples/themes/darcula.json) e [`cyberpunk.json`](examples/themes/cyberpunk.json).

Un tema può cambiare anche le icone:

    "icons": {
      "folder": ["M1.8 12.7V3.3h4.4l1.5 1.9h6.5v7.5z"],
      "play": "<svg …>…</svg>"
    },
    "files": {
      "rs": { "color": "#ffb86b" },
      "test.ts": { "icon": "check", "color": "#4fd1c5" },
      "Dockerfile": { "icon": "terminal" }
    }

`icons` sostituisce un'icona ovunque compare. `files` decide icona e colore dei file dal nome intero o
da ciò che segue uno dei suoi punti; vince la voce più lunga. Un'icona è il nome di una inclusa, un
elenco di tracciati SVG in un riquadro 16×16 o un documento SVG intero. Conta solo la forma: il colore
è quello dell'interfaccia, o `color` per i file. Un'icona che non si vedrebbe fa rifiutare il tema.

Le icone incluse sono `folder`, `plus`, `terminal`, `play`, `stop`, `debug`, `resume`, `pause`,
`step_over`, `step_into`, `step_out`, `rerun`, `edit`, `more`, `branch`, `github`, `gitlab`,
`plugin`, `chevron_right`, `chevron_down`, `close`, `minimize`, `maximize`, `check`, `accept_right`,
`accept_left`, `copy`, `up`, `down`, `search`, `settings`, `text`, `code`, `braces`, `class`,
`markdown`, `image`, `ignored`, `warning`, `info` e, per Nuovo progetto, `java`, `python`,
`javascript`, `typescript`, `rust`, `spring`, `angular`, `react`, `vue`, `svelte`, `fastapi`.

I due temi inclusi riprendono i colori di IntelliJ IDEA. Il codice usa JetBrains Mono, incluso
nell'app con licenza [OFL](crates/app/assets/JetBrainsMono-OFL.txt); si cambia da Impostazioni, Editor.

Preferenze, temi caricati e sessione stanno nella cartella `developme`, il vecchio nome, dentro quella di
configurazione del sistema (`~/.config` su Linux).

## Aggiornamenti

All'avvio e una volta al giorno Fucina chiede a GitHub se c'è una nuova versione. All'avvio propone
subito di installarla; altrimenti, o se scegli «Più tardi», lo dice nella barra di stato, dove basta
un clic. Se accetti scarica il pacchetto adatto, ne controlla l'impronta e, se le release sono
[firmate](#firma-delle-release), la firma, prova che
si avvii e solo allora sostituisce il programma. Si usa dal riavvio successivo. Dove Fucina è stata
installata da `.deb` o `.rpm` il sistema chiede la password.

«Cerca aggiornamenti…», nel menu File, controlla subito; il controllo automatico si spegne da
Impostazioni, Generale. Una copia compilata dal codice si aggiorna da lì.

## Pacchetti

I pacchetti si creano su GitHub, con il workflow «Release»:

- a mano, da Actions, «Run workflow»: si scaricano dagli Artifacts dell'esecuzione;
- con un tag uguale alla versione in `Cargo.toml`, per esempio `v0.1.0`: in più pubblica
  la release, se test e pacchetti riescono su Linux e Windows. macOS è facoltativo, perché a volte
  GitHub non ha Mac liberi: rieseguendo poi solo quel lavoro, il suo pacchetto si aggiunge.

Escono `.deb`, `.rpm` e `.tar.gz` per Linux x64, un installer e uno `.zip` per Windows x64, un
`.dmg` per Mac Apple Silicon e Intel. Non sono firmati con un certificato: alla prima apertura
Windows e macOS avvisano.

### Firma delle release

L'impronta in `SHA256SUMS` scopre un pacchetto rovinato, non uno sostituito da chi riesce a
scrivere nella release. Per questo l'elenco si può firmare con una chiave Ed25519: la parte
privata resta in un secret di GitHub, quella pubblica sta nel programma, che senza una firma
giusta non installa niente. Finché la chiave non c'è tutto funziona come prima, senza firma.
Per attivarla, in quest'ordine:

1. crea la chiave, fuori dal repository, e conservane una copia al sicuro:
   `openssl genpkey -algorithm ed25519 -out fucina-firma.pem`;
2. in GitHub, Settings, Secrets and variables, Actions, crea il secret `UPDATE_SIGNING_KEY` con
   tutto il contenuto di `fucina-firma.pem`. Da qui le release escono con `SHA256SUMS.sig`;
3. scrivi la parte pubblica in `SIGNING_KEY`, in `crates/app/src/updater.rs`. Sono le 64 cifre di
   `openssl pkey -in fucina-firma.pem -pubout -outform DER | tail -c 32 | xxd -p -c 32`.

Le versioni uscite con la chiave accettano solo release firmate con quella: il workflow si ferma
prima di pubblicare se il secret manca o non corrisponde. Chi ha una versione precedente continua
ad aggiornarsi senza controllare la firma. Se perdi la chiave privata, chi ha già la pubblica deve
scaricare a mano una versione con la chiave nuova.

## Struttura

| Crate | Contenuto |
|---|---|
| `crates/core` | Testo, cursore, annulla, file. Nessuna dipendenza dalla UI |
| `crates/plugin-api` | Contratto dei plugin e `PluginHost` |
| `crates/plugin-sdk` | Ciò che serve a scrivere un plugin, incluso o esterno |
| `crates/plugin-wasm` | Esegue i plugin esterni e ne controlla le azioni |
| `crates/plugins/claude` | Conversazione con Claude Code |
| `crates/plugins/docker` | Container, immagini e Compose |
| `crates/plugins/git` | Integrazione con git |
| `crates/plugins/local-model` | Agente con Ollama e LM Studio, completamento con Ollama |
| `crates/plugins/never-lost-again` | Cose da fare di `TODO.md`, affidate agli assistenti |
| `crates/plugins/text-tools` | Plugin di esempio |
| `crates/app` | Finestra, progetto, schede, menu, impostazioni |

## Scrivere un plugin

Un plugin implementa il trait `Plugin`. Riceve una copia del documento e restituisce
azioni; l'editor le controlla e le applica come un solo passo di annullamento.

- `manifest` dichiara nome e comandi, che compaiono da soli nella palette
  e tra le scorciatoie. Con `menu: true` il plugin ha anche un menu nella barra, con il suo nome.
- `run_command` esegue un comando.
- `on_event` reagisce a apertura, salvataggio imminente e salvataggio avvenuto.
- `panels` nel manifest e `Action::SetPanel` aggiungono pannelli con righe, caselle, un campo
  di testo e pulsanti. `on_panel` riceve i clic.
- `on_response` riceve l'esito di ciò che il plugin ha chiesto: eseguire un programma in
  background, un testo o una scelta dell'utente.
- `PanelContent::chat` mostra una conversazione. `Action::StartProcess` avvia un programma con cui
  dialogare una riga alla volta.
- `PanelContent::summary` mostra un riepilogo con numeri e barra sopra le righe.
- `Action::Assign` affida un compito a un altro plugin, che lo riceve in `on_task` e può rifiutarlo.
- `on_typing`, se `wants_typing`, propone un testo con `Action::Suggest` quando l'utente smette di
  scrivere.
- `Action::Remember` conserva un valore, che `restore` ridà all'avvio.

Per un plugin incluso parti da `crates/plugins/text-tools` e registralo in `plugins()`, dentro
`crates/app/src/main.rs`.

### Un plugin esterno

Il codice è lo stesso: dipende da `crates/plugin-sdk`, che contiene anche tutto `plugin-api`, e finisce
con una riga che elenca i permessi. Senza un permesso, le azioni che lo richiedono vengono rifiutate.

    export_plugin!(WordCount, [ReadProject]);

I permessi sono `ReadProject`, `EditDocument`, `WriteProject`, `Assign` e `RunPrograms`; le azioni che
coprono sono in `crates/plugin-api/src/external.rs`. L'esempio completo è in
[`examples/plugins/conta-parole`](examples/plugins/conta-parole/src/lib.rs):

    cargo build --release --target wasm32-unknown-unknown -p conta-parole

Il file da installare è `target/wasm32-unknown-unknown/release/conta_parole.wasm`. Anche un plugin
incluso che usa il crate SDK si può compilare così:

    cargo rustc --release --lib --crate-type cdylib --target wasm32-unknown-unknown \
        -p developme-plugin-never-lost-again

Dentro un file `.wasm` `std::fs`, `std::process`, `std::net` e `std::time` non funzionano. I file del
progetto si leggono con `read_file`, e `is_macos` dice quali tasti proporre. I percorsi usano sempre
`/`. Una risposta con un'azione rifiutata si scarta tutta. L'identificatore e il nome non possono
essere quelli di un plugin incluso, e una scorciatoia già presa si ignora. Il plugin va ricompilato
quando cambia `API_VERSION`: se non corrisponde, Fucina lo dice e non lo carica.

## Licenza

Fucina è distribuita con licenza [MIT](LICENSE). Il font incluso, JetBrains Mono, ha la licenza
[OFL](crates/app/assets/JetBrainsMono-OFL.txt).
