//! The chat page. It shows what the backend sends: a [`View`] of the
//! conversation (the recap of a loaded prompt and everything said since),
//! with the turn in progress assembled from the stream on top of it. The
//! whole prompt stays in the backend; Save downloads it from there.

use dioxus::{html::HasFileData, prelude::*};

use misanthropic::{
    dioxus::{
        opts::{self, HeadingLevel},
        IntoElement, Options,
    },
    exports::{
        base64::{self, engine::GeneralPurpose, Engine},
        futures::StreamExt,
    },
    prompt::{
        message::{Block, DocumentSource, Image, MediaType},
        Prompt, UserMessage,
    },
};
use model::{response::Success, view::View};
use wasm_bindgen::{prelude::Closure, JsCast};

use crate::{client::Client, utils::sleep_ms};

const CSS: Asset = asset!("/assets/styling/chat.css");
/// The client should be a global resource. It will be shared across all views.
static CLIENT: GlobalSignal<Client> = GlobalSignal::new(Client::new);
const BASE64: GeneralPurpose = base64::engine::general_purpose::STANDARD;
static DEFAULT_DRAG_CLOSURE: GlobalSignal<
    Closure<dyn FnMut(web_sys::DragEvent)>,
> = GlobalSignal::new(|| {
    Closure::wrap(Box::new(|e: web_sys::DragEvent| e.prevent_default())
        as Box<dyn FnMut(_)>)
});

/// Display options for the toggles' states.
fn options(thinking: bool, tool_calls: bool, system: bool) -> Options {
    let mut options = Options::default();
    if thinking {
        options.thought = opts::Thought::Show {
            class: "thought show".into(),
        };
    }
    if tool_calls {
        options.tool_use = opts::ToolUse::Show {
            show_name: Some(HeadingLevel::H3),
            class: "tool-use".into(),
        };
        options.tool_result = opts::ToolResult::Show {
            error: "tool-result error".into(),
            ok: "tool-result ok".into(),
        };
    }
    if system {
        options.system = opts::System::Show {
            class: "system".into(),
        };
    }
    options
}

/// What to render: the view's messages and the turn in progress, as a
/// [`Prompt`] so the crate's renderer can draw it.
fn shown(view: &View) -> Prompt {
    Prompt {
        system: view.system.clone(),
        messages: view.messages.clone(),
        ..Prompt::default()
    }
}

/// Where the conversation came from and how it is set up.
fn banner(view: &View) -> Element {
    let banner = &view.banner;
    let source = banner.source.clone().unwrap_or_else(|| "fresh chat".into());
    let hidden = match (view.hidden, view.hidden_blocks) {
        (0, _) => None,
        (n, 0) => Some(format!(
            "{n} earlier message(s) not shown (--recap). Save downloads \
             the whole prompt."
        )),
        (n, b) => Some(format!(
            "{n} earlier message(s), and {b} block(s) of the first one \
             shown, not shown (--recap). Save downloads the whole prompt."
        )),
    };
    let usage = |label: &str, c: &misanthropic::response::TokenCounts| {
        format!(
            "{label} in: {} | cache w: {} | cache r: {} | out: {}",
            c.input_tokens,
            c.cache_creation_input_tokens.unwrap_or(0),
            c.cache_read_input_tokens.unwrap_or(0),
            c.output_tokens,
        )
    };
    rsx! {
        div {
            class: "banner",
            div {
                class: "banner-title",
                "{source} on {banner.model}"
            }
            div {
                "{banner.messages} message(s) · {banner.tools} tool(s) · tool choice {banner.tool_choice} · max_tokens {banner.max_tokens}"
            }
            if !banner.server_tools.is_empty() {
                div {
                    class: if banner.server_tools_run { "banner-warn" } else { "" },
                    if banner.server_tools_run {
                        "Server tools can run: {banner.server_tools.join(\", \")}. Their calls leave this machine, from Anthropic's side; nothing else does but the request."
                    } else {
                        "Server tools in the prompt ({banner.server_tools.join(\", \")}) cannot run under this tool choice."
                    }
                }
            }
            if let Some(endpoint) = &banner.endpoint {
                div {
                    class: "banner-warn",
                    "Requests go to {endpoint}, not to Anthropic."
                }
            }
            if let Some(dump) = &banner.dump {
                div { "Saving to {dump} after every exchange." }
            }
            for note in banner.notes.iter() {
                div { class: "banner-note", "{note}" }
            }
            if let Some(hidden) = hidden {
                div { class: "banner-note", "{hidden}" }
            }
            if let Some(last) = &view.last {
                div { class: "usage", {usage("last turn —", last)} }
                div { class: "usage", {usage("session —", &view.total)} }
            }
        }
    }
}

#[component]
pub fn Chat() -> Element {
    let mut attachments = use_signal(Vec::<Block>::new);
    let mut connected = use_signal(|| false);
    let mut dragged_file_supported = use_signal(|| false);
    let mut dragged_over = use_signal(|| false);
    let mut failures = use_signal(|| 0);
    let mut view = use_signal(View::default);
    // The view's messages plus the turn in progress.
    let mut prompt = use_signal(Prompt::default);
    let mut shift_held = use_signal(|| false);
    let mut show_system = use_signal(|| false);
    let mut show_thought = use_signal(|| false);
    let mut show_tool_use = use_signal(|| false);
    // Set from the backend's flags on the first view only.
    let mut display_set = use_signal(|| false);
    let mut notice = use_signal(|| None::<String>);

    // Suppress the browser's default drop (opening the file in a new tab).
    use_effect(|| {
        let window = web_sys::window().expect("no global `window` exists");
        for event in ["dragover", "drop"] {
            if let Err(e) = window.add_event_listener_with_callback(
                event,
                DEFAULT_DRAG_CLOSURE.read().as_ref().unchecked_ref(),
            ) {
                log::error!("could not suppress default {event}: {e:?}");
            }
        }
    });

    let _stream_task = use_resource(move || async move {
        loop {
            let mut stream = loop {
                match CLIENT.read().stream().await {
                    Ok(stream) => {
                        connected.set(true);
                        break stream;
                    }
                    Err(e) => {
                        log::error!("Failed to connect to stream: {e}");
                        *failures.write() += 1;
                        sleep_ms(1000).await;
                    }
                }
            };

            while let Some(event) = stream.next().await {
                match event {
                    Ok(Ok(Success::View(new))) => {
                        if !*display_set.peek() {
                            show_thought.set(new.display.thinking);
                            show_tool_use.set(new.display.tool_calls);
                            display_set.set(true);
                        }
                        prompt.set(shown(&new));
                        view.set(new);
                    }
                    Ok(Ok(Success::Stream(event))) => {
                        // The turn in progress. Its last event (the whole
                        // message) is followed by a view that replaces it.
                        if let Err(e) =
                            prompt.write().handle_stream_event(event)
                        {
                            log::warn!("Could not apply a stream event: {e}");
                        }
                    }
                    Ok(Ok(Success::Notice(text))) => notice.set(Some(text)),
                    Ok(Err(e)) => notice.set(Some(e.to_string())),
                    Err(e) => log::error!("Event stream error: {e}"),
                }
            }
            connected.set(false);
        }
    });

    let mut input_buffer = use_signal(String::new);

    if !*connected.read() {
        return rsx! {
            document::Link { rel: "stylesheet", href: CSS }
            div {
                class: "chat connecting",
                {format!("Connecting{}", ".".repeat(*failures.read() % 4))}
            }
        };
    }

    let opts = options(
        *show_thought.read(),
        *show_tool_use.read(),
        *show_system.read() && view.read().display.system_allowed,
    );
    let system_allowed = view.read().display.system_allowed;

    rsx! {
        document::Stylesheet { href: CSS }

        {banner(&view.read())}

        div {
            class: "chat",
            {prompt.read().into_element_custom(1337, &opts)}
        }

        if let Some(text) = notice.read().as_ref() {
            div { class: "notice", "{text}" }
        }

        div {
            class: "input",
            form {
                // Dioxus 0.7 submits forms by default; sending is driven by
                // the textarea's Enter handler instead.
                onsubmit: move |e| e.prevent_default(),
                textarea {
                    class: "input-box",
                    class: if *dragged_over.read() { "dragged-over" } else { "" },
                    class: if *dragged_file_supported.read() {
                        "dragged-file-supported"
                    } else { "" },
                    placeholder: "Type your message, or drop a saved prompt (.json) here to load it.\n\nImages, PDFs and text files dropped here are attached to your next message.",
                    autofocus: true,
                    value: "{input_buffer}",
                    oninput: move |e| input_buffer.set(e.value()),
                    onkeydown: move |e| async move {
                        if e.key() == Key::Shift {
                            shift_held.set(true);
                            return;
                        }
                        if e.key() == Key::Enter && !*shift_held.read() {
                            e.prevent_default();
                            let content = input_buffer.read().to_string();
                            if !content.trim().is_empty() {
                                let mut message = UserMessage::from(content);
                                // Kept until the backend has them.
                                let attached = attachments.read().clone();
                                let sent = attached.len();
                                message.extend(attached);
                                match CLIENT.read().send(message).await {
                                    Ok(()) => {
                                        input_buffer.write().clear();
                                        attachments.write().drain(..sent);
                                        notice.set(None);
                                    }
                                    Err(e) => {
                                        // Whether the backend is there is
                                        // for the event stream to say.
                                        log::error!("Failed to send message: {e}");
                                        notice.set(Some(format!("Not sent: {e}")));
                                    }
                                }
                            }
                        }
                    },
                    onkeyup: move |e| {
                        if e.key() == Key::Shift {
                            shift_held.set(false);
                        }
                    },
                    ondragover: move |e| {
                        e.prevent_default();
                        dragged_over.set(true);
                        let files = e.files();
                        let supported = files.len() == 1 && {
                            let name = files[0].name();
                            MediaType::is_supported(&name)
                                || name.ends_with(".json")
                                || name.ends_with(".pdf")
                                || name.ends_with(".txt")
                        };
                        dragged_file_supported.set(supported);
                    },
                    ondragleave: move |e| {
                        e.prevent_default();
                        dragged_over.set(false);
                        dragged_file_supported.set(false);
                    },
                    ondrop: move |e| async move {
                        e.prevent_default();
                        e.stop_propagation();
                        dragged_over.set(false);
                        dragged_file_supported.set(false);
                        let files = e.files();
                        if files.len() != 1 {
                            notice.set(Some(format!(
                                "Drop one file at a time ({} dropped).",
                                files.len()
                            )));
                            return;
                        }
                        let file = &files[0];
                        let name = file.name();
                        let data = match file.read_bytes().await {
                            Ok(data) if !data.is_empty() => data,
                            Ok(_) => {
                                notice.set(Some(format!("{name} is empty.")));
                                return;
                            }
                            Err(e) => {
                                notice.set(Some(format!("Could not read {name}: {e}")));
                                return;
                            }
                        };

                        // A saved prompt: the backend loads it under the
                        // same rules as --load, or says why not.
                        if name.ends_with(".json") {
                            match CLIENT.read().load(&name, data.to_vec()).await {
                                Ok(()) => notice.set(None),
                                Err(e) => notice.set(Some(format!("Not loaded: {e}"))),
                            }
                            return;
                        }

                        let block = if name.ends_with(".pdf") {
                            Block::document_with_citations(
                                DocumentSource::from_base64(BASE64.encode(&data)),
                            )
                        } else if name.ends_with(".txt") {
                            Block::document_with_citations(DocumentSource::from_text(
                                String::from_utf8_lossy(&data).into_owned(),
                            ))
                        } else if let Some(format) = MediaType::detect(&name) {
                            Image::from_compressed(format, &data).into()
                        } else {
                            notice.set(Some(format!("{name}: unsupported file type.")));
                            return;
                        };
                        attachments.write().push(block);
                    }
                }
            }
        }

        div {
            class: "attachments",
            {attachments.read().iter().map(|block| {
                block.into_element_custom(1338, &opts)
            })}
        }

        div {
            class: "toggles",
            // A toggle only for what the backend sends (its display flags).
            if view.read().display.thinking {
                button {
                    class: "toggle",
                    class: if *show_thought.read() { "active" } else { "" },
                    onmousedown: move |e| {
                        e.prevent_default();
                        let shown = *show_thought.read();
                        show_thought.set(!shown);
                    },
                    "Thoughts"
                }
            }
            if view.read().display.tool_calls {
                button {
                    class: "toggle",
                    class: if *show_tool_use.read() { "active" } else { "" },
                    onmousedown: move |e| {
                        e.prevent_default();
                        let shown = *show_tool_use.read();
                        show_tool_use.set(!shown);
                    },
                    "Tool Use"
                }
            }
            if system_allowed {
                button {
                    class: "toggle",
                    class: if *show_system.read() { "active" } else { "" },
                    onmousedown: move |e| {
                        e.prevent_default();
                        let shown = *show_system.read();
                        show_system.set(!shown);
                    },
                    "System"
                }
            }
            // The backend serves the whole prompt as an attachment.
            a {
                class: "toggle save",
                href: Client::download_url(),
                "Save"
            }
        }
    }
}
