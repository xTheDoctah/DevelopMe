//! Il dialogo con Ollama e LM Studio, tramite `curl`.
//!
//! Con Ollama si usa la sua API e non quella compatibile con OpenAI: è l'unica che lascia
//! scegliere il contesto, che altrimenti può essere troppo piccolo per lavorare sui file.

use std::{env, path::Path, sync::OnceLock};

use developme_plugin_api::{Process, ProcessOutput};
use serde_json::{Value, json};

use crate::{
    Message,
    tools::{self, Call},
};

/// In token. Di più rallenta molto i modelli che non stanno tutti nella scheda grafica.
const CONTEXT: usize = 16_384;
/// Per completare il codice basta meno, e occupa meno memoria.
const FILL_CONTEXT: usize = 4_096;
/// In caratteri: lascia posto a istruzioni, strumenti e risposta.
const HISTORY: usize = 36_000;

const INSTRUCTIONS: &str = "You are a coding assistant inside the Fucina code editor, working \
in the user's project. Use the tools to look at the project before answering questions about it, \
and to make the changes the user asks for. Never invent file contents: read them. Paths are \
relative to the project folder. Make the smallest change that solves the problem. The <editor> \
block says what the user is looking at; it is context, not a request. When you are done, reply \
briefly, in the user's language, without repeating code you already wrote to files.";

#[derive(Debug, Clone, Copy, PartialEq)]
enum Protocol {
    Ollama,
    OpenAi,
}

#[derive(Debug, PartialEq)]
pub struct Server {
    pub name: &'static str,
    protocol: Protocol,
}

pub static SERVERS: [Server; 2] = [
    Server {
        name: "LM Studio",
        protocol: Protocol::OpenAi,
    },
    Server {
        name: "Ollama",
        protocol: Protocol::Ollama,
    },
];

#[derive(Debug, Clone, PartialEq)]
pub struct Model {
    pub name: String,
    pub server: &'static Server,
    /// Sa usare gli strumenti. Vero anche quando il server non lo dice.
    pub tools: bool,
    /// Sa scrivere ciò che manca in mezzo a un testo.
    pub insert: bool,
}

static OLLAMA: OnceLock<String> = OnceLock::new();

/// Usa un indirizzo al posto di quello in `OLLAMA_HOST`, che un'app avviata dal menu può
/// non vedere. Vale solo prima della prima richiesta.
pub fn set_ollama_address(address: &str) {
    OLLAMA.set(ollama_address(address)).ok();
}

/// `OLLAMA_HOST` serve anche al server, quindi può dire "ogni indirizzo" o mancare di parti.
fn ollama_address(host: &str) -> String {
    let host = host.trim().trim_end_matches('/');
    if host.starts_with("http://") || host.starts_with("https://") {
        return host.replace("//0.0.0.0", "//127.0.0.1");
    }
    let (name, port) = host.rsplit_once(':').unwrap_or((host, "11434"));
    let name = match name {
        "" | "0.0.0.0" => "127.0.0.1",
        name => name,
    };
    format!("http://{name}:{port}")
}

impl Server {
    fn address(&self) -> &'static str {
        match self.protocol {
            Protocol::Ollama => {
                OLLAMA.get_or_init(|| ollama_address(&env::var("OLLAMA_HOST").unwrap_or_default()))
            }
            Protocol::OpenAi => "http://127.0.0.1:1234",
        }
    }

    pub fn is_on_this_computer(&self) -> bool {
        is_local(self.address())
    }

    pub fn list_models(&self) -> Process {
        let path = match self.protocol {
            Protocol::Ollama => "/api/tags",
            Protocol::OpenAi => "/v1/models",
        };
        let mut process = curl(&format!("{}{path}", self.address()));
        process
            .arguments
            .extend(["--max-time", "5"].map(str::to_owned));
        process
    }

    pub fn models(&'static self, answer: &str) -> Vec<Model> {
        let answer: Value = serde_json::from_str(answer).unwrap_or_default();
        let (list, name) = match self.protocol {
            Protocol::Ollama => ("models", "name"),
            Protocol::OpenAi => ("data", "id"),
        };
        let models = answer[list].as_array().into_iter().flatten();
        models
            .filter_map(|model| {
                let name = model[name].as_str()?;
                // Le versioni vecchie di Ollama non lo dicono.
                let known = model["capabilities"].as_array();
                let can = |what: &str| known.is_none_or(|list| list.iter().any(|c| c == what));
                // Gli altri servono a cercare testi simili, non a rispondere.
                (!name.contains("embed") && can("completion")).then(|| Model {
                    name: name.to_owned(),
                    server: self,
                    tools: can("tools"),
                    insert: self.protocol == Protocol::Ollama && can("insert"),
                })
            })
            .collect()
    }
}

fn is_local(address: &str) -> bool {
    ["127.0.0.1", "localhost", "[::1]"]
        .iter()
        .any(|host| address.contains(&format!("//{host}")))
}

/// Chiede cosa scrivere tra due pezzi di codice. La risposta è una riga sola. `chats` dice
/// che lo stesso modello serve alla conversazione: con un altro contesto Ollama lo
/// ricaricherebbe a ogni passaggio dall'una all'altra.
pub fn fill_in(model: &str, before: &str, after: &str, chats: bool) -> Process {
    let ollama = &SERVERS[1];
    let body = json!({
        "model": model,
        "prompt": before,
        // Se è vuoto Ollama risponde come in una conversazione.
        "suffix": if after.is_empty() { "\n" } else { after },
        "stream": false,
        "options": {
            "num_ctx": if chats { CONTEXT } else { FILL_CONTEXT },
            "num_predict": 96,
            "temperature": 0,
            "stop": ["\n\n", "<|file_separator|>", "<|fim_prefix|>", "<|endoftext|>"],
        },
    });
    post(&format!("{}/api/generate", ollama.address()), &body)
}

/// Il testo proposto, o l'errore del server.
pub fn filled_in(answer: &str, after: &str) -> Result<String, String> {
    let answer: Value = serde_json::from_str(answer).unwrap_or_default();
    if let Some(error) = answer["error"].as_str() {
        return Err(error.to_owned());
    }
    let mut text = answer["response"].as_str().unwrap_or_default().trim_end();
    // Spesso i modelli riscrivono la riga che c'è già dopo.
    let next = after.lines().map(str::trim).find(|line| !line.is_empty());
    if let Some((start, last)) = text.rsplit_once('\n')
        && Some(last.trim()) == next
    {
        text = start.trim_end();
    }
    Ok(text.to_owned())
}

fn post(address: &str, body: &Value) -> Process {
    let mut process = curl(address);
    let options = [
        "--header",
        "Content-Type: application/json",
        "--data-binary",
        "@-",
    ];
    process.arguments.extend(options.map(str::to_owned));
    process.input = body.to_string();
    process
}

fn curl(address: &str) -> Process {
    Process {
        program: "curl".into(),
        arguments: ["--silent", "--show-error", "--no-buffer", address]
            .map(str::to_owned)
            .to_vec(),
        directory: env::temp_dir(),
        // Un proxy non saprebbe raggiungere questo computer.
        environment: match is_local(address) {
            true => vec![("NO_PROXY".into(), "127.0.0.1,localhost,::1".into())],
            false => Vec::new(),
        },
        ..Process::default()
    }
}

/// [`Model::key`] di un modello di Ollama.
pub fn ollama_key(name: &str) -> String {
    format!("{}/{name}", SERVERS[1].name)
}

impl Model {
    /// Lo stesso modello può essere su entrambi i server.
    pub fn key(&self) -> String {
        format!("{}/{}", self.server.name, self.name)
    }

    pub fn ask(&self, messages: &[Message], project: &Path, with_tools: bool) -> Process {
        let protocol = self.server.protocol;
        let system = format!("{INSTRUCTIONS}\nProject folder: {}", project.display());
        let mut history = vec![json!({"role": "system", "content": system})];
        history.extend((recent(messages).iter()).map(|message| encode(message, protocol)));
        let mut body = json!({"model": self.name, "messages": history, "stream": true});
        if with_tools {
            body["tools"] = tools::definitions();
        }
        let path = match protocol {
            Protocol::Ollama => {
                body["options"] = json!({"num_ctx": CONTEXT});
                "/api/chat"
            }
            Protocol::OpenAi => "/v1/chat/completions",
        };
        post(&format!("{}{path}", self.server.address()), &body)
    }
}

/// Ciò che sta nel contesto. Prima si dimenticano i risultati degli strumenti più vecchi,
/// che si possono richiedere, poi le domande più vecchie con le loro risposte.
fn recent(messages: &[Message]) -> Vec<Message> {
    let mut messages = messages.to_vec();
    let size = |messages: &[Message]| -> usize { messages.iter().map(length).sum() };
    let last = messages.len().saturating_sub(4);
    for index in 0..last {
        if size(&messages) <= HISTORY {
            break;
        }
        if let Message::Tool { result, .. } = &mut messages[index]
            && result.len() > 200
        {
            *result = "[removed to save space: call the tool again if needed]".into();
        }
    }
    while size(&messages) > HISTORY {
        let next = (messages.iter().skip(1)).position(|m| matches!(m, Message::User(_)));
        let Some(next) = next else { break };
        messages.drain(..=next);
    }
    messages
}

fn length(message: &Message) -> usize {
    match message {
        Message::User(text) => text.len(),
        Message::Assistant { text, calls } => {
            let calls: usize = calls.iter().map(|call| call.arguments.len()).sum();
            text.len() + calls
        }
        Message::Tool { result, .. } => result.len(),
    }
}

fn encode(message: &Message, protocol: Protocol) -> Value {
    let function = |call: &Call| match protocol {
        Protocol::Ollama => {
            json!({"function": {"name": call.name, "arguments": call.values()}})
        }
        Protocol::OpenAi => json!({"id": call.id, "type": "function",
            "function": {"name": call.name, "arguments": call.arguments}}),
    };
    match message {
        Message::User(text) => json!({"role": "user", "content": text}),
        Message::Assistant { text, calls } => {
            let mut encoded = json!({"role": "assistant", "content": text});
            if !calls.is_empty() {
                encoded["tool_calls"] = calls.iter().map(function).collect();
            }
            encoded
        }
        Message::Tool { call, result } => match protocol {
            Protocol::Ollama => json!({"role": "tool", "tool_name": call.name, "content": result}),
            Protocol::OpenAi => json!({"role": "tool", "tool_call_id": call.id, "content": result}),
        },
    }
}

/// Una risposta che arriva a pezzi, una riga alla volta.
#[derive(Default)]
pub struct Answer {
    pub text: String,
    /// Finora ha solo ragionato.
    pub thinking: bool,
    calls: Vec<Call>,
    /// Righe che non sono parte della risposta: di solito un errore.
    other: String,
    failure: Option<String>,
}

impl Answer {
    pub fn receive(&mut self, line: &str) {
        let data = line.strip_prefix("data:").unwrap_or(line).trim();
        if data.is_empty() || data == "[DONE]" || line.starts_with("event:") {
            return;
        }
        let Ok(value) = serde_json::from_str::<Value>(data) else {
            self.other += data;
            self.other.push('\n');
            return;
        };
        if let Some(error) = value.get("error").filter(|error| !error.is_null()) {
            let message = error["message"].as_str().or(error.as_str());
            self.failure = Some(message.map_or_else(|| error.to_string(), str::to_owned));
            return;
        }
        // Ollama manda `message`, gli altri `choices[0].delta`.
        let part = match value.get("message") {
            Some(message) => message,
            None => &value["choices"][0]["delta"],
        };
        let reasoning = ["thinking", "reasoning", "reasoning_content"];
        if (reasoning.iter()).any(|name| part[name].as_str().is_some_and(|text| !text.is_empty())) {
            self.thinking = true;
        }
        if let Some(text) = part["content"].as_str().filter(|text| !text.is_empty()) {
            self.text += text;
            self.thinking = false;
        }
        for call in part["tool_calls"].as_array().into_iter().flatten() {
            self.receive_call(call);
        }
    }

    fn receive_call(&mut self, call: &Value) {
        let function = &call["function"];
        let name = function["name"].as_str().unwrap_or_default();
        // Ollama manda ogni chiamata intera, gli altri un pezzo alla volta con il numero.
        let whole = function["arguments"].is_object();
        let index = match call["index"].as_u64() {
            Some(index) if !whole => index as usize,
            _ => self.calls.len(),
        };
        // Un numero assurdo non deve riempire la memoria.
        if index > self.calls.len() {
            return;
        }
        if index == self.calls.len() {
            self.calls.push(Call {
                id: format!("call_{index}"),
                ..Call::default()
            });
        }
        let known = &mut self.calls[index];
        if let Some(id) = call["id"].as_str().filter(|id| !id.is_empty()) {
            known.id = id.to_owned();
        }
        if !name.is_empty() {
            known.name = name.to_owned();
        }
        match &function["arguments"] {
            Value::String(part) => known.arguments += part,
            whole @ Value::Object(_) => known.arguments = whole.to_string(),
            _ => {}
        }
    }

    pub fn error(&self, output: &ProcessOutput) -> Option<String> {
        if self.failure.is_some() {
            return self.failure.clone();
        }
        let answered = !self.text.is_empty() || !self.calls.is_empty();
        if output.success && (answered || self.other.is_empty()) {
            return None;
        }
        let parts = [self.other.trim(), output.stderr.as_str()];
        let parts: Vec<_> = parts.into_iter().filter(|part| !part.is_empty()).collect();
        Some(parts.join("\n"))
    }

    /// Il testo, senza il ragionamento che certi modelli ci scrivono dentro, e gli
    /// strumenti chiesti.
    pub fn finish(self) -> (String, Vec<Call>) {
        let text = match self.text.rsplit_once("</think>") {
            Some((_, text)) => text,
            None => &self.text,
        };
        (text.trim().to_owned(), self.calls)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ollama_host_can_be_partial() {
        for (host, expected) in [
            ("", "http://127.0.0.1:11434"),
            ("0.0.0.0:11435", "http://127.0.0.1:11435"),
            ("casa", "http://casa:11434"),
            (":80", "http://127.0.0.1:80"),
            ("https://casa/", "https://casa"),
        ] {
            assert_eq!(ollama_address(host), expected);
        }
        assert!(is_local("http://localhost:1") && !is_local("http://casa:1"));
    }

    #[test]
    fn repeated_lines_are_not_suggested() {
        let answer = json!({"response": "a + b\n}\n"}).to_string();
        assert_eq!(filled_in(&answer, "\n}\n"), Ok("a + b".into()));
        assert_eq!(filled_in(&answer, "\nfn"), Ok("a + b\n}".into()));
        let error = json!({"error": "no"}).to_string();
        assert_eq!(filled_in(&error, ""), Err("no".into()));
    }

    /// Con il vero `curl`, su un server che risponde a pezzi.
    #[test]
    fn requests_reach_the_server() {
        use std::{
            io::{BufRead, BufReader, Read, Write},
            net::TcpListener,
            process::{Command, Stdio},
            thread,
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/api/chat", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream);
            let mut length = 0;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let line = line.trim().to_lowercase();
                if let Some(value) = line.strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
                if line.is_empty() {
                    break;
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let answer = "HTTP/1.0 200 OK\r\n\r\n{\"message\":{\"content\":\"ci\"}}\n\
                {\"message\":{\"content\":\"ao\"},\"done\":true}\n";
            reader.get_mut().write_all(answer.as_bytes()).unwrap();
            String::from_utf8(body).unwrap()
        });
        let body = json!({"testo": "è\n@"});
        let process = post(&address, &body);
        let mut child = Command::new(&process.program)
            .args(&process.arguments)
            .envs(process.environment)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        input.write_all(process.input.as_bytes()).unwrap();
        drop(input);
        let output = child.wait_with_output().unwrap();
        assert_eq!(server.join().unwrap(), body.to_string());
        let mut answer = Answer::default();
        let lines = String::from_utf8(output.stdout).unwrap();
        lines.lines().for_each(|line| answer.receive(line));
        assert_eq!(answer.finish().0, "ciao");
    }
}
