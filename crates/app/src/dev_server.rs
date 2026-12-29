//! Il server di sviluppo della pagina da esaminare. Se all'indirizzo non risponde nessuno, il
//! debug lo avvia nel pannello Esecuzione e alla fine lo ferma; se c'è già, lo lascia com'è.

use std::{
    io::{self, Read, Write},
    net::{TcpStream, ToSocketAddrs},
    path::PathBuf,
    time::{Duration, Instant},
};

use gpui::{AsyncWindowContext, Context, WeakEntity, Window};

use crate::{debug_adapter::Found, docks::DEBUG, run::RunConfiguration, workspace::Workspace};

/// Quello di `ng serve`.
pub const DEFAULT: &str = "http://localhost:4200";

/// Quanto può metterci a rispondere: la prima compilazione può essere lunga.
const PATIENCE: Duration = Duration::from_secs(180);
const PAUSE: Duration = Duration::from_millis(500);
/// Per una singola prova.
const ATTEMPT: Duration = Duration::from_secs(2);

/// Un indirizzo del web.
#[derive(Debug, Clone, PartialEq)]
pub struct Address {
    /// Completo, per il browser.
    pub url: String,
    host: String,
    port: u16,
    path: String,
    secure: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Reply {
    Nobody,
    /// Accetta la connessione ma non risponde: sta ancora compilando.
    Silent,
    Ready,
}

impl Address {
    /// Vuoto vale [`DEFAULT`]. `http://` si può omettere.
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = match text.trim() {
            "" => DEFAULT,
            text => text,
        };
        let wrong =
            || format!("indirizzo non valido: «{text}», usa per esempio http://localhost:4200");
        let (secure, rest) = match text.split_once("://") {
            Some((scheme, rest)) if scheme.eq_ignore_ascii_case("http") => (false, rest),
            Some((scheme, rest)) if scheme.eq_ignore_ascii_case("https") => (true, rest),
            Some(_) => return Err(wrong()),
            None => (false, text),
        };
        if text.chars().any(|ch| ch.is_whitespace() || ch.is_control()) {
            return Err(wrong());
        }
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let (place, path) = rest.split_at(end);
        // Tra quadre ci sono gli indirizzi IPv6, che contengono altri due punti.
        let after = place.rfind(']').map_or(0, |end| end + 1);
        let (host, port) = match place[after..].rfind(':') {
            Some(colon) => {
                let (host, port) = place.split_at(after + colon);
                (host, port[1..].parse().map_err(|_| wrong())?)
            }
            None => (place, if secure { 443 } else { 80 }),
        };
        let inside = host
            .strip_prefix('[')
            .and_then(|host| host.strip_suffix(']'));
        let valid = inside.is_some() || !host.contains(['[', ']', ':', '@', '\\']);
        let host = inside.unwrap_or(host);
        if host.is_empty() || port == 0 || !valid {
            return Err(wrong());
        }
        let path = path.split('#').next().unwrap_or_default();
        let path = match path.starts_with('/') {
            true => path.to_owned(),
            false => format!("/{path}"),
        };
        let scheme = if secure { "https" } else { "http" };
        Ok(Self {
            url: format!("{scheme}://{rest}"),
            host: host.to_owned(),
            port,
            path,
            secure,
        })
    }

    /// Blocca per qualche secondo al più: va chiamata in background.
    fn probe(&self) -> Reply {
        let addresses = (self.host.as_str(), self.port).to_socket_addrs();
        let mut reply = Reply::Nobody;
        // `localhost` può essere sia IPv4 sia IPv6, e il server ascoltare solo su uno.
        for address in addresses.into_iter().flatten() {
            let Ok(stream) = TcpStream::connect_timeout(&address, ATTEMPT) else {
                continue;
            };
            // Per HTTPS servirebbe una libreria: basta che ascolti.
            if self.secure || self.answers(stream).unwrap_or(false) {
                return Reply::Ready;
            }
            reply = Reply::Silent;
        }
        reply
    }

    /// Va bene qualsiasi risposta di HTTP, anche un errore: la pagina lo mostrerà.
    fn answers(&self, mut stream: TcpStream) -> io::Result<bool> {
        stream.set_read_timeout(Some(ATTEMPT))?;
        stream.set_write_timeout(Some(ATTEMPT))?;
        let Self {
            host, port, path, ..
        } = self;
        let host = match host.contains(':') {
            true => format!("[{host}]"),
            false => host.clone(),
        };
        write!(
            stream,
            "GET {path} HTTP/1.1\r\nHost: {host}:{port}\r\nAccept: text/html\r\n\
             Connection: close\r\n\r\n"
        )?;
        let mut start = [0; 5];
        stream.read_exact(&mut start)?;
        Ok(&start == b"HTTP/")
    }
}

impl Workspace {
    /// Cerca il debugger e il browser e, se va tutto bene, aspetta il server di sviluppo.
    pub fn debug_page(
        &mut self,
        address: Result<Address, String>,
        find: impl FnOnce() -> Result<Found, String> + Send + 'static,
        configuration: RunConfiguration,
        root: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let found = cx.background_executor().spawn(async move { find() });
        let task = cx.spawn_in(window, async move |this, cx| {
            // Prima questo: senza un browser il server partirebbe per niente.
            let found = found.await?;
            let address = address?;
            wait(&this, &address, &configuration, root, cx).await?;
            Ok(found)
        });
        (self.debugger).update(cx, |debugger, cx| debugger.begin(task, cx));
    }

    /// Avvia il comando della configurazione, se non è già in corso.
    fn start_dev_server(
        &mut self,
        address: &Address,
        configuration: &RunConfiguration,
        root: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<u64, String> {
        let RunConfiguration { name, command, .. } = configuration;
        if let Some(run) = self.console.read(cx).running(name) {
            // Lo ha avviato l'utente, e sta ancora partendo.
            return Ok(run);
        }
        if command.is_empty() {
            return Err(format!(
                "nessuno risponde a {}, e «{name}» non ha un comando per avviare il server",
                address.url
            ));
        }
        self.launch(configuration, &root, window, cx);
        let run = self.console.read(cx).running(name);
        self.dev_server = run;
        run.ok_or_else(|| "il server di sviluppo non è partito".to_owned())
    }

    /// Ferma il server, se lo ha avviato il debug.
    pub fn end_dev_server(&mut self, cx: &mut Context<Self>) {
        if let Some(run) = self.dev_server.take() {
            (self.console).update(cx, |console, cx| console.end(run, cx));
        }
    }
}

/// Se la sessione si annulla, questo lavoro cade con lei.
async fn wait(
    workspace: &WeakEntity<Workspace>,
    address: &Address,
    configuration: &RunConfiguration,
    root: PathBuf,
    cx: &mut AsyncWindowContext,
) -> Result<(), String> {
    let gone = |_| "progetto chiuso".to_owned();
    let mut run = None;
    let mut waited = Duration::ZERO;
    let mut root = Some(root);
    loop {
        let probed = address.clone();
        let attempt = cx.background_executor().spawn(async move {
            let start = Instant::now();
            (probed.probe(), start.elapsed())
        });
        let (reply, spent) = attempt.await;
        if reply == Reply::Ready {
            break;
        }
        if waited.is_zero() {
            let text = format!("Aspetto {}…", address.url);
            workspace
                .update(cx, |this, cx| {
                    let debugger = &this.debugger;
                    debugger.update(cx, |debugger, cx| debugger.set_waiting(text, cx))
                })
                .map_err(gone)?;
        }
        if let (Reply::Nobody, Some(root)) = (reply, root.take()) {
            let started = workspace.update_in(cx, |this, window, cx| {
                this.start_dev_server(address, configuration, root, window, cx)
            });
            run = Some(started.map_err(gone)??);
        }
        if waited >= PATIENCE {
            return Err(format!(
                "{} non risponde dopo {} minuti: controlla nel pannello Esecuzione che il server \
                 di sviluppo parta, e che l'indirizzo sia il suo",
                address.url,
                PATIENCE.as_secs() / 60
            ));
        }
        cx.background_executor().timer(PAUSE).await;
        waited += PAUSE + spent;
        let over = workspace.read_with(cx, |this, cx| {
            run.is_some_and(|run| !this.console.read(cx).is_run(run))
        });
        if over.map_err(gone)? {
            return Err(format!(
                "il server di sviluppo è finito prima di rispondere a {}: il motivo è nel \
                 pannello Esecuzione",
                address.url
            ));
        }
    }
    if run.is_some() {
        // Al posto dell'output del server.
        let shown = workspace.update_in(cx, |this, window, cx| this.open_tool(DEBUG, window, cx));
        shown.map_err(gone)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{
        io::{BufRead, BufReader},
        net::TcpListener,
        thread,
    };

    use super::*;

    #[test]
    fn addresses_are_understood() {
        for (text, url, host, port, path) in [
            ("", DEFAULT, "localhost", 4200, "/"),
            (
                "localhost:8080",
                "http://localhost:8080",
                "localhost",
                8080,
                "/",
            ),
            ("https://a.it", "https://a.it", "a.it", 443, "/"),
            ("http://a/b?c#d", "http://a/b?c#d", "a", 80, "/b?c"),
            ("http://a?c", "http://a?c", "a", 80, "/?c"),
            ("HTTP://[::1]:5/x:y", "http://[::1]:5/x:y", "::1", 5, "/x:y"),
        ] {
            let address = Address::parse(text).unwrap();
            assert_eq!(address.url, url);
            assert_eq!((address.host.as_str(), address.port), (host, port));
            assert_eq!(address.path, path);
        }
        for wrong in [
            "main.py x",
            "file:///etc",
            "http://",
            "http://:80",
            "http://a:x",
            "http://a:0",
            "http://a:99999",
            "http://u@a",
            "http://::1",
        ] {
            assert!(Address::parse(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_server_is_ready_when_it_answers() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let address = Address::parse(&format!("127.0.0.1:{port}")).unwrap();
        let server = thread::spawn(move || {
            for answer in ["HTTP/1.1 404 Not Found\r\n\r\n", "SSH-2.0"] {
                let (mut stream, _) = listener.accept().unwrap();
                // Chiudendo con una richiesta letta a metà, la risposta potrebbe non arrivare.
                let mut request = String::new();
                let mut lines = BufReader::new(stream.try_clone().unwrap());
                while !request.ends_with("\r\n\r\n") {
                    assert!(lines.read_line(&mut request).unwrap() > 0);
                }
                assert!(request.starts_with("GET / "));
                stream.write_all(answer.as_bytes()).unwrap();
            }
        });
        assert_eq!(address.probe(), Reply::Ready);
        assert_eq!(address.probe(), Reply::Silent);
        server.join().unwrap();
        // Un processo che un'altra prova sta avviando può tenere aperta la porta per un attimo.
        let start = Instant::now();
        while address.probe() != Reply::Nobody {
            assert!(start.elapsed() < Duration::from_secs(20));
            thread::sleep(Duration::from_millis(20));
        }
    }
}
