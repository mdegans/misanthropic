use misanthropic::{
    exports::futures::{Stream, StreamExt},
    prompt::UserMessage,
    sse,
};
use model::response::Response;

/// Where the backend listens (its `--addr` default).
pub const BACKEND: &str = "http://127.0.0.1:8079";

#[derive(thiserror::Error, Debug)]
pub enum Error {
    #[error(transparent)]
    Reqwest(#[from] reqwest::Error),
    #[error(transparent)]
    Events(#[from] sse::Error<reqwest::Error>),
    #[error(transparent)]
    SerdeWasmBindgen(#[from] serde_wasm_bindgen::Error),
    #[error("JsValue error: {0:?}")]
    JsValue(wasm_bindgen::JsValue),
    /// The backend refused the request, saying why.
    #[error("{0}")]
    Refused(String),
}

/// `Ok` if the backend took the request, or else its reason: the body, or
/// the status when that is empty.
async fn accepted(response: reqwest::Response) -> Result<(), Error> {
    let status = response.status();
    if status.is_success() {
        return Ok(());
    }
    let reason = response.text().await?;
    Err(Error::Refused(match reason.is_empty() {
        true => status.to_string(),
        false => reason,
    }))
}

#[derive(Clone)]
pub struct Client {
    client: reqwest::Client,
}

impl Client {
    pub fn new() -> Self {
        Self {
            client: reqwest::Client::new(),
        }
    }

    /// The backend's events: the view on connect, then every change.
    pub async fn stream(
        &self,
    ) -> Result<impl Stream<Item = Result<Response, Error>>, Error> {
        let response =
            self.client.get(format!("{BACKEND}/events")).send().await?;

        // No limit: a view has the whole conversation, from our own backend
        let events = sse::Parser::with_limit(usize::MAX);
        Ok(events.events(response.bytes_stream()).map(|event| {
            let event = event?;
            let val =
                js_sys::JSON::parse(&event.data).map_err(Error::JsValue)?;
            let event: Response = serde_wasm_bindgen::from_value(val)?;
            Ok(event)
        }))
    }

    /// Send the person's message. A refusal carries the backend's reason.
    pub async fn send(&self, message: UserMessage) -> Result<(), Error> {
        let response = self
            .client
            .post(format!("{BACKEND}/message"))
            .json(&message)
            .send()
            .await?;
        accepted(response).await
    }

    /// Load a saved prompt, as `--load` would. A refusal carries the
    /// backend's reason.
    pub async fn load(&self, name: &str, bytes: Vec<u8>) -> Result<(), Error> {
        let response = self
            .client
            .post(format!("{BACKEND}/load"))
            .query(&[("name", name)])
            // The backend takes JSON bodies only (so any cross-origin post
            // must preflight); a saved prompt is JSON.
            .header("content-type", "application/json")
            .body(bytes)
            .send()
            .await?;
        accepted(response).await
    }

    /// The whole prompt's download link, for Save.
    pub fn download_url() -> String {
        format!("{BACKEND}/prompt.json")
    }
}
