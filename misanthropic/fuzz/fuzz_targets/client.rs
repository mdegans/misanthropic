//! An HTTP response, however broken, through the whole client: no call panics,
//! and no error or line of the log quotes the credential, or another secret of
//! the request.
//!
//! The server is this process, on a Unix socket, so that a night of requests
//! takes none of the machine's ports.
#![no_main]
use futures::StreamExt;
use libfuzzer_sys::{fuzz_mutator, fuzz_target};
use misanthropic::{
    Client, Prompt, exports::reqwest, stream::FilterExt, tool::McpServer,
};
use std::{
    io::{Read, Write},
    os::unix::net::UnixListener,
    sync::{LazyLock, Mutex},
};

/// In a response: the credential, as a proxy that shows the request has it.
const KEY: &str = "@KEY@";
/// Its random part, but for the last, which makes it the length of a key.
const SECRET: &str = "Zq7Xw2Vb9Nm4Kj6Hg8Fd3Sa5Po1Iu0YtReWqLkJhGfDsAzXcVbNmQp";

/// In a response: the request's body, and the same as a string in JSON has it.
const REQUEST: &str = "@REQUEST@";
const QUOTED: &str = "@QUOTED@";
/// An MCP server's token, and a password in its URL.
const TOKEN: &str = "mcpT9hYb3Kq8ZxW5vRj2";
const PASSWORD: &str = "pwdL4nGc7Tf1QeU6sDm0";

/// How to answer, by the numbers, and the body.
static ANSWER: Mutex<(u8, u8, String)> = Mutex::new((0, 0, String::new()));
static LOG: Mutex<String> = Mutex::new(String::new());

struct Log;

impl log::Log for Log {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.target().starts_with("misanthropic")
    }

    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            let mut log = LOG.lock().unwrap();
            log.push_str(&record.args().to_string());
            log.push('\n');
        }
    }

    fn flush(&self) {}
}

fn key() -> String {
    let start = format!("sk-ant-api03-{SECRET}");
    // Not a letter that JSON or a URL escapes
    let rest = misanthropic::Key::LEN - start.len();
    start + &SECRET.chars().rev().cycle().take(rest).collect::<String>()
}

struct Setup {
    client: Client,
    runtime: tokio::runtime::Runtime,
    key: String,
    _directory: tempfile::TempDir,
}

static SETUP: LazyLock<Mutex<Setup>> = LazyLock::new(|| {
    log::set_logger(&Log).expect("the only one");
    log::set_max_level(log::LevelFilter::Trace);

    let directory = tempfile::tempdir().expect("a temporary directory");
    let socket = directory.path().join("socket");
    let listener = UnixListener::bind(&socket).expect("a socket");
    std::thread::spawn(move || {
        for connection in listener.incoming() {
            let mut connection = connection.expect("a connection");
            // The request: all of it, or closing early is an error for the
            // client
            let mut request = Vec::new();
            let mut buffer = [0; 4096];
            while !is_whole(&request) {
                match connection.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => request.extend_from_slice(&buffer[..n]),
                }
            }
            let (how, headers, body) = ANSWER.lock().unwrap().clone();
            let request = String::from_utf8_lossy(&request);
            let sent = request.split_once("\r\n\r\n").unwrap_or_default().1;
            let quoted = serde_json::Value::from(sent).to_string();
            let body = body
                .replace(KEY, &key())
                .replace(REQUEST, sent)
                .replace(QUOTED, quoted.trim_matches('"'));
            let _hung_up = connection.write_all(&answer(how, headers, &body));
        }
    });

    let http = reqwest::Client::builder()
        .unix_socket(socket.as_path())
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("an HTTP client");
    let key = key();
    let mut client = Client::new(key.clone()).expect("a key");
    client = client.base_url("http://localhost").expect("a URL");
    client.inner = http.clone();
    client.loopback = http;
    Mutex::new(Setup {
        client,
        runtime: tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a runtime"),
        key,
        _directory: directory,
    })
});

/// Whether an HTTP request has come, body and all.
fn is_whole(request: &[u8]) -> bool {
    let text = String::from_utf8_lossy(request);
    let Some((head, body)) = text.split_once("\r\n\r\n") else {
        return false;
    };
    let length = head.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.eq_ignore_ascii_case("content-length")
            .then(|| value.trim().parse::<usize>().ok())?
    });
    body.len() >= length.unwrap_or(0)
}

/// The response that `how` says, with `body`.
fn answer(how: u8, headers: u8, body: &str) -> Vec<u8> {
    const STATUS: [u16; 8] = [200, 200, 200, 400, 401, 429, 500, 529];
    const TYPES: [&str; 4] = [
        "application/json",
        "text/event-stream",
        "text/html",
        "\u{e9}",
    ];

    let mut head = format!(
        "HTTP/1.1 {} Status\r\nconnection: close\r\ncontent-type: {}\r\n",
        STATUS[usize::from(how % 8)],
        TYPES[usize::from(headers % 4)],
    );
    // A body that is cut off
    let cut = if headers & 4 > 0 { 7 } else { 0 };
    head += &format!("content-length: {}\r\n", body.len() + cut);
    if headers & 8 > 0 {
        head += "retry-after: 99999999999999\r\nx-should-retry: true\r\n";
    }
    if headers & 16 > 0 {
        head += &format!("request-id: {}\r\n", key());
    }
    if headers & 32 > 0 {
        // Whatever the body starts with
        let value: String =
            body.chars().filter(|c| !c.is_control()).take(40).collect();
        head += &format!(
            "anthropic-ratelimit-requests-reset: {value}\r\n\
             anthropic-ratelimit-requests-limit: {value}\r\n\
             request-id: {value}\r\n"
        );
    }
    [head.as_bytes(), b"\r\n", body.as_bytes()].concat()
}

/// Every error of a call to the client, as text.
async fn call(client: &Client, which: u8) -> Vec<String> {
    /// The two ways an error is shown.
    fn show<T, E>(result: Result<T, E>) -> Vec<String>
    where
        E: std::fmt::Display + std::fmt::Debug,
    {
        result
            .err()
            .map(|e| format!("{e} {e:?}"))
            .into_iter()
            .collect()
    }

    let id = "msgbatch_1";
    let url = format!("https://me:{PASSWORD}@mcp.example/{PASSWORD}");
    let server =
        McpServer::new("wiki", url).authorization_token(TOKEN.to_owned());
    let prompt = Prompt::user("Hi!").add_mcp_server(server);
    match which % 12 {
        0 | 1 => show(client.message(prompt).await),
        2 | 3 => match client.stream(prompt).await {
            Ok(stream) => {
                stream
                    .with_message()
                    .flat_map(|item| futures::stream::iter(show(item)))
                    .collect()
                    .await
            }
            Err(error) => show::<(), _>(Err(error)),
        },
        4 | 5 => show(client.batch_results(id).await),
        6 => show(client.batch_meta(id).await),
        7 => show(client.batches_page(Default::default()).await),
        8 => show(client.models().await),
        9 => show(client.count_tokens(prompt).await),
        10 => show(client.files_page(Default::default()).await),
        _ => show(client.skills_page(Default::default()).await),
    }
}

fuzz_target!(|input: (u8, u8, u8, &str)| {
    let (which, how, headers, body) = input;
    let setup = SETUP.lock().expect("a crash ends the process");
    *ANSWER.lock().unwrap() = (how, headers, body.to_owned());
    let limit = if headers & 64 > 0 { 64 } else { usize::MAX };
    let client = setup.client.clone().buffer_limit(limit);
    LOG.lock().unwrap().clear();

    let errors = setup.runtime.block_on(call(&client, which));
    // As it says: no 8 characters in a row, but for the public start
    let key = &setup.key["sk-ant-api03-".len()..];
    let log = LOG.lock().unwrap();
    for text in errors.iter().chain([&*log]) {
        for secret in [key, TOKEN, PASSWORD] {
            for at in 0..=secret.len() - 8 {
                let quoted = &secret[at..at + 8];
                assert!(!text.contains(quoted), "quotes {quoted}: {text}");
            }
        }
    }
});

fuzz_mutator!(|data: &mut [u8], size: usize, max: usize, seed: u32| {
    misanthropic_fuzz::mutate(data, size, max, seed, 3)
});
