use std::{borrow::Cow, collections::BTreeMap};

use serde::{Deserialize, Serialize};

use crate::{
    Prompt,
    tool::{
        self, Mailbox, MethodDef, Methods, Notifications, ServerMethodDef,
        Tool, Typed, Use,
    },
};

/// Container [`Tool`] that calls [`Tool`]s. Nestable, however consider if this
/// is really necessary.
///
/// Tools are offered in insertion order, which leads the cached prefix: it is
/// deterministic only if tools are registered in a fixed order. Append new
/// tools at the end so the earlier tools' cache still hits.
///
/// [`call`]: ToolBox::call
pub struct ToolBox {
    /// Name of the [`ToolBox`].
    name: Cow<'static, str>,
    /// Map of [`MethodDef::name`] to tool name of the [`Tool`] to call.
    ///
    /// Stores namespaced function names in the format `tool__function`.
    pub(crate) method_to_tool_name: BTreeMap<Cow<'static, str>, String>,
    /// The [`Tool`]s, in insertion order — the order [`Tool::definitions`]
    /// renders them in, so appending one keeps the earlier tools' cache.
    tools: Vec<Box<dyn Tool + Send>>,
    /// Map of tool names to their index in `tools`.
    tool_index: BTreeMap<String, usize>,
    /// This box's outbox — owns the aggregate channel. Each tool gets a
    /// send-only [`derive`](Mailbox::derive)d handle on it; the box's own
    /// receiver is taken by [`Tool::subscribe`]. `None` after
    /// [`teardown_tools`](Self::teardown_tools) drops it (unless the stream
    /// is parked with it); a nested [`ToolBox`]
    /// adopts its parent's (send-only) handle here (see [`ToolBox`]'s
    /// [`Tool::connect`]).
    mailbox: Option<Mailbox>,
    /// The consumer end a driver left here after a run (see
    /// [`teardown_and_park`](Self::teardown_and_park)), handed out again by
    /// the next [`Tool::subscribe`].
    parked: Option<Notifications>,
    /// Source-path prefix for stamping child mailboxes. `None` at the root (a
    /// source is the bare tool name); `Some("root/child")` once nested, so
    /// sources compose `parent/child/leaf`.
    source_prefix: Option<String>,
    /// When `true`, this box adds no `box__` segment to wire names or routes.
    /// See [`flat`](Self::flat).
    flat: bool,
}

impl Default for ToolBox {
    fn default() -> Self {
        Self {
            name: "toolbox".into(), // module syntax, snake case
            method_to_tool_name: BTreeMap::new(),
            tools: Vec::new(),
            tool_index: BTreeMap::new(),
            mailbox: Some(Mailbox::new("toolbox")),
            parked: None,
            source_prefix: None,
            flat: false,
        }
    }
}

impl ToolBox {
    /// Separator between namespace segments in a fully-qualified method name
    /// (`box__tool__method`).
    ///
    /// `__` rather than `::` because Anthropic requires tool names to match
    /// `^[a-zA-Z0-9_-]{1,128}$`, which rejects colons.
    pub const SEP: &'static str = "__";

    /// Create a new [`ToolBox`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Create a new, named, [`ToolBox`].
    ///
    /// # Errors
    /// Unless the name is 1 to 128 ASCII letters, digits, `_` and `-`, as the
    /// API has it for a tool's. That limit is on the whole
    /// `box__tool__method`, so keep it short.
    pub fn named(
        name: impl Into<Cow<'static, str>>,
    ) -> Result<Self, &'static str> {
        let name = name.into();

        let is_allowed =
            |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-');
        if !(1..=128).contains(&name.len()) || !name.bytes().all(is_allowed) {
            return Err("ToolBox name must be 1 to 128 ASCII letters, \
                        digits, `_` and `-`.");
        }

        Ok(Self {
            name,
            ..Self::default()
        })
    }

    /// Create a `ToolBox` that adds **no** `box__` segment to wire names or
    /// routes: a [`FLAT`](Methods::FLAT) tool's methods reach the wire
    /// completely bare (`create_post`), a namespaced tool's as `tool__method`.
    /// The box still has a [`name`](Tool::name) (state key, mailbox source) —
    /// flatness only affects method naming. Bare names forfeit the collision
    /// protection namespacing exists for; [`push_boxed`](Self::push_boxed)
    /// debug-asserts that no route is claimed by two different tools.
    pub fn flat() -> Self {
        Self {
            flat: true,
            ..Self::default()
        }
    }

    /// Add a [`Tool`] to the [`ToolBox`].
    ///
    /// # Note:
    /// - A duplicate [`MethodDef`] (by name) overwrites the earlier route, and a
    ///   [`Tool`] whose name already exists replaces the earlier tool in place
    ///   (keeping its position). Stale routes from a differing method set are
    ///   not pruned, so treat tool names as unique.
    ///
    /// # Panics
    /// In a debug build, if a *different* tool has a method of the same route.
    /// In a release build the new one takes it over.
    // Deliberate builder-style name (mirrors `add_boxed`); not `ops::Add::add`.
    #[allow(clippy::should_implement_trait)]
    pub fn add(mut self, tool: impl Tool + 'static) -> Self {
        self.push(tool);
        self
    }

    /// Add a boxed [`Tool`] to the [`ToolBox`]. See [`add`](Self::add) for
    /// what happens to duplicates, and its debug panic.
    pub fn add_boxed(mut self, tool: Box<dyn Tool + Send>) -> Self {
        self.push_boxed(tool);
        self
    }

    /// Push a [`Tool`] to the [`ToolBox`]. Like [`add`](Self::add), on a
    /// reference.
    pub fn push(&mut self, tool: impl Tool + 'static) {
        self.push_boxed(Box::new(tool));
    }

    /// Add a typed [`Methods`] tool, wrapping it in [`Typed`] so it satisfies
    /// [`Tool`].
    pub fn add_typed<T: Methods + Send + 'static>(mut self, tool: T) -> Self {
        self.push(Typed(tool));
        self
    }

    /// Push a typed [`Methods`] tool, wrapping it in [`Typed`] so it satisfies
    /// [`Tool`].
    pub fn push_typed<T: Methods + Send + 'static>(&mut self, tool: T) {
        self.push(Typed(tool));
    }

    /// Push a boxed [`Tool`] to the [`ToolBox`]. Like
    /// [`add_boxed`](Self::add_boxed), on a reference.
    pub fn push_boxed(&mut self, mut tool: Box<dyn Tool + Send>) {
        // Build a route per definition. Custom methods are namespaced under
        // this box (`box__tool__method`); a server-declared def (e.g. the
        // client-executed `memory` tool) keeps its fixed bare wire name — the
        // model emits exactly that, so prefixing it would break routing. A bare
        // name has no `box__` prefix to strip on descent, so it passes through
        // nested boxes untouched, which is what makes it reachable from the
        // root. A [`flat`](Self::flat) box adds no segment of its own.
        for def in tool.definitions() {
            // The API runs these: no call to one comes here. An MCP toolset's
            // name is its server's besides, which a tool's may be too.
            if matches!(&def, MethodDef::Server(def) if !def.is_client_side()) {
                continue;
            }
            let route = if def.is_server() || self.flat {
                def.name().to_string()
            } else {
                format!("{}{}{}", self.name, Self::SEP, def.name())
            };
            let claimed = self
                .method_to_tool_name
                .insert(route.clone().into(), tool.name().to_string());
            // Two *different* tools claiming one route is unreachable code
            // waiting to run — the risk `flat` naming reintroduces. Replacing
            // a same-named tool stays a documented overwrite.
            debug_assert!(
                claimed.as_deref().is_none_or(|t| t == tool.name()),
                "method route `{route}` already claimed by tool \
                 `{}`; renaming or un-flattening one of the tools is required",
                claimed.as_deref().unwrap_or_default(),
            );
        }

        // Hand the tool a send-only handle on this box's channel, stamped with
        // its (namespaced) source, so it can push [`Notification`]s. Skipped once
        // the box has been torn down (no mailbox).
        if let Some(mailbox) = &self.mailbox {
            let source = match &self.source_prefix {
                Some(prefix) => format!("{prefix}/{}", tool.name()),
                None => tool.name().to_string(),
            };
            tool.connect(mailbox.derive(source));
        }

        // A same-named tool is replaced in place, so it keeps its position
        // (and the cached prefix up to it).
        match self.tool_index.get(tool.name()) {
            Some(&index) => {
                // Can't panic, because `tool_index` only holds the places
                // of what was pushed to `tools`, which only grows.
                #[allow(unused_variables)] // because of the `log` feature
                let existing = std::mem::replace(&mut self.tools[index], tool);
                #[cfg(feature = "log")]
                log::debug!("Tool replaced: {}", existing.name());
            }
            None => {
                self.tool_index
                    .insert(tool.name().to_string(), self.tools.len());
                self.tools.push(tool);
            }
        }
    }

    /// Names of all [`Tool`]s in the [`ToolBox`], in insertion order.
    pub fn tool_names(&self) -> impl Iterator<Item = &str> {
        self.tools.iter().map(|tool| tool.name())
    }

    /// The [`Tool`] named `name`, if any.
    pub(crate) fn tool_mut(
        &mut self,
        name: &str,
    ) -> Option<&mut (dyn Tool + Send + 'static)> {
        let index = *self.tool_index.get(name)?;
        Some(self.tools.get_mut(index)?.as_mut())
    }

    /// Names of all the [`MethodDef`]s in the [`ToolBox`].
    pub fn method_names(&self) -> impl ExactSizeIterator<Item = &str> {
        self.method_to_tool_name.keys().map(|name| name.as_ref())
    }

    /// Install this toolbox into `prompt`: set [`Prompt::tools`], then run
    /// each tool's [`on_init`] via [`init_tools`]. Call this once when
    /// (re)loading a conversation.
    ///
    /// The prompt keeps, first and in order, the definitions a box has no
    /// part in: the tools the API runs ([`WebSearch`], an [`McpToolset`], …)
    /// and [`Wait`]. The toolbox's (namespaced) [`definitions`] take the
    /// place of all the others, whose calls nothing else could answer. So a
    /// prompt authored elsewhere, or with an older tool set, always picks up
    /// the current methods.
    ///
    /// Method injection lives here, on the top-level box, rather than in
    /// [`init_tools`] / [`on_init`] so a *nested* [`ToolBox`] never clobbers
    /// its parent's method set during fan-out.
    ///
    /// # Errors
    /// - If the prompt keeps a tool of the same name as one of the box's, and
    ///   the two differ in more than a cache breakpoint.
    /// - If a tool's [`on_init`] fails.
    ///
    /// [`WebSearch`]: tool::WebSearch
    /// [`McpToolset`]: tool::McpToolset
    /// [`Wait`]: tool::Wait
    /// [`definitions`]: Tool::definitions
    /// [`on_init`]: Tool::on_init
    /// [`init_tools`]: Self::init_tools
    pub async fn prepare(
        &mut self,
        prompt: &mut Prompt,
    ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let ours = self.definitions();
        let kept = prompt.tools.iter().flatten().filter(|def| match def {
            MethodDef::Custom(_) => false,
            MethodDef::Server(ServerMethodDef::Wait(_)) => true,
            MethodDef::Server(def) => !def.is_client_side(),
        });
        let mut tools = Vec::with_capacity(ours.len());
        for def in kept {
            match ours.iter().find(|ours| Self::same_name(def, ours)) {
                None => tools.push(def.clone()),
                // As on a second run: the box's stays in its place.
                Some(ours) if Self::same_definition(def, ours)? => {}
                Some(_) => {
                    crate::utils::cold_path();
                    return Err(format!(
                        "the prompt and the toolbox `{}` both define `{}`, \
                         and differently: leave it out of one",
                        self.name,
                        def.name(),
                    )
                    .into());
                }
            }
        }
        tools.extend(ours);
        prompt.tools = Some(tools);
        self.init_tools(prompt).await
    }

    /// Whether the API would take these for one tool. An MCP toolset is only
    /// that of another toolset of its server.
    fn same_name(a: &MethodDef, b: &MethodDef) -> bool {
        let is_mcp = |def: &MethodDef| {
            matches!(def, MethodDef::Server(ServerMethodDef::McpToolset(_)))
        };
        is_mcp(a) == is_mcp(b) && a.name() == b.name()
    }

    /// Whether they are the same, but for a cache breakpoint.
    fn same_definition(
        a: &MethodDef,
        b: &MethodDef,
    ) -> serde_json::Result<bool> {
        let unmarked = |def| {
            let mut json = serde_json::to_value(def)?;
            if let Some(map) = json.as_object_mut() {
                map.remove("cache_control");
            }
            serde_json::Result::Ok(json)
        };
        Ok(unmarked(a)? == unmarked(b)?)
    }

    /// Run each tool's [`on_init`](Tool::on_init). [`prepare`](Self::prepare)
    /// calls this, and installs the definitions too.
    ///
    /// # Errors
    /// If any tool's fails, with all their messages. The others still run, but
    /// the `prompt` is put back as it was. What they started stays: call
    /// [`teardown_tools`](Self::teardown_tools).
    pub async fn init_tools(
        &mut self,
        prompt: &mut Prompt,
    ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let mut errors = Vec::new();
        let backup = prompt.clone();

        for tool in self.tools.iter_mut() {
            #[cfg(feature = "log")]
            log::debug!("Initializing tool: {}", tool.name());

            if let Err(e) = tool.on_init(prompt).await {
                #[cfg(feature = "log")]
                log::error!("Error initializing tool {}: {}", tool.name(), e);
                errors.push(e);
            }
        }

        if errors.is_empty() {
            Ok(())
        } else {
            *prompt = backup;
            Err(errors
                .iter()
                .map(|e| e.to_string())
                .collect::<Vec<_>>()
                .join("\n")
                .into())
        }
    }

    /// Run each tool's [`on_turn`](Tool::on_turn). Call this before each turn.
    ///
    /// # Errors
    /// If any tool's fails, with all their messages. The others still run, but
    /// the `prompt` is put back as it was.
    pub async fn update_turn_context(
        &mut self,
        prompt: &mut Prompt,
    ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let mut errors = Vec::new();
        let backup = prompt.clone();

        for tool in self.tools.iter_mut() {
            #[cfg(feature = "log")]
            log::debug!("Updating turn context for tool: {}", tool.name());

            if let Err(e) = tool.on_turn(prompt).await {
                #[cfg(feature = "log")]
                log::error!(
                    "Error updating turn context for tool {}: {}",
                    tool.name(),
                    e
                );
                errors.push(e);
            }
        }

        if errors.is_empty() {
            Ok(())
        } else {
            *prompt = backup;
            Err(errors
                .iter()
                .map(|e| e.to_string())
                .collect::<Vec<_>>()
                .join("\n")
                .into())
        }
    }

    /// [`teardown_tools`](Self::teardown_tools), giving back the stream
    /// [`Tool::subscribe`] handed out, so the next subscriber — a resumed
    /// `Chat` — gets it, with whatever the tools pushed in between still
    /// queued. The box keeps its own sender with it, to connect a tool added
    /// before then: no one is waiting for a parked stream to close.
    #[cfg(any(feature = "chat", test))]
    pub(crate) async fn teardown_and_park(
        &mut self,
        prompt: &mut Prompt,
        notifications: Notifications,
    ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let mailbox = self.mailbox.clone();
        let outcome = self.teardown_tools(prompt).await;
        self.mailbox = mailbox;
        self.parked = Some(notifications);
        outcome
    }

    /// Tear down all tools in the toolbox — releasing external resources they
    /// acquired in [`on_init`](crate::tool::Tool::on_init). Call this once when a
    /// conversation ends.
    ///
    /// Unlike [`init_tools`](Self::init_tools), teardown is **best-effort**:
    /// every tool is torn down even if an earlier one errors (so one failure
    /// can't leak the rest), and the [`Prompt`] is **not** rolled back. Errors
    /// are collected and joined into the returned message.
    pub async fn teardown_tools(
        &mut self,
        prompt: &mut Prompt,
    ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let mut errors = Vec::new();

        for tool in self.tools.iter_mut() {
            #[cfg(feature = "log")]
            log::debug!("Tearing down tool: {}", tool.name());

            if let Err(e) = tool.on_teardown(prompt).await {
                #[cfg(feature = "log")]
                log::error!("Error tearing down tool {}: {}", tool.name(), e);
                errors.push(e);
            }
        }

        // Drop our own outbox so a `recv()`-driven consumer can see the stream
        // close once the tools (which hold the other senders) also drop theirs.
        self.mailbox = None;

        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors
                .iter()
                .map(|e| e.to_string())
                .collect::<Vec<_>>()
                .join("\n")
                .into())
        }
    }
}

#[derive(Serialize, Deserialize)]
struct State {
    /// The box's name when saved: for the reader, not restored.
    name: Cow<'static, str>,
    tools: serde_json::Map<String, serde_json::Value>,
}

#[async_trait::async_trait]
impl Tool for ToolBox {
    fn name(&self) -> &str {
        &self.name
    }

    /// The [`MethodDef`]s for all [`Tool`]s in the [`ToolBox`], in insertion
    /// order. Register tools in a fixed order so identical boxes share a
    /// prompt cache, and append new ones so earlier tools' cache still hits.
    fn definitions(&self) -> Vec<MethodDef> {
        self.tools
            .iter()
            .flat_map(|tool| {
                tool.definitions().into_iter().map(|mut def| {
                    // Prefix custom method names with this box's segment
                    // (they already carry `tool__method`); leave server defs
                    // bare so their fixed wire name survives every nesting
                    // level, and add nothing when the box is
                    // [`flat`](Self::flat). See [`push_boxed`](Self::push_boxed).
                    if !self.flat
                        && let Some(method) = def.as_method_mut()
                    {
                        method.name = Cow::Owned(format!(
                            "{}{}{}",
                            self.name(),
                            Self::SEP,
                            method.name
                        ));
                    }
                    def
                })
            })
            .collect()
    }

    /// Route the [`Use`] to the appropriate [`Tool`] in the [`ToolBox`].
    async fn call(&mut self, call: Use) -> tool::Result {
        #[cfg(feature = "log")]
        log::debug!("ToolBox call: {:?}", call);
        // A toolset is one route, whatever its member.
        let route = call.toolset_name.as_ref().unwrap_or(&call.name);
        let tool_name = match self.method_to_tool_name.get(route.as_ref()) {
            Some(tool_name) => {
                #[cfg(feature = "log")]
                log::debug!("Method found: `{}`", call.name);
                tool_name.clone()
            }
            None => {
                // This can happen if somehow the Prompt and ToolBox are out of
                // sync because the ToolBox methods do not match the
                // Prompt::tools.
                let mut available_methods: String =
                    self.method_names().collect::<Vec<_>>().join(", ");
                if available_methods.is_empty() {
                    available_methods = "None".to_string();
                }
                // Either Anthropic or misanthropic is broken. The assistant
                // should not be able to call a tool that doesn't exist unless
                // the developer has made a mistake.
                return call.result(
                    format!(
                        "Method `{method_name}` not found in ToolBox `{toolbox_name}`. This is almost certainly the developer's fault. Available methods: {available_methods}",
                        method_name = call.name,
                        toolbox_name = self.name(),
                        available_methods = available_methods
                    ),
                )
                .error();
            }
        };

        // Borrow the fields apart: the name and flatness are read below.
        let index = self.tool_index.get(&tool_name).copied();
        if let Some(tool) = index.map(|index| &mut self.tools[index]) {
            // Strip this box's own namespace segment before descending, so a
            // sub-tool sees a name relative to itself. A nested [`ToolBox`]
            // keys its routes by its *own* name only (`tool__method`), so it
            // would not recognize the outer-qualified `box__tool__method` we
            // looked up here. Leaf tools read only the end of the name, so
            // this is a no-op for them. A
            // [`flat`](Self::flat) box added no segment, so none is stripped —
            // guarded rather than assumed, against a method name that happens
            // to start with `{box}__`.
            let mut call = call;
            let prefix = format!("{}{}", self.name, Self::SEP);
            if !self.flat
                && let Some(rest) =
                    call.name.strip_prefix(prefix.as_str()).map(str::to_owned)
            {
                call.name = Cow::Owned(rest);
            }
            // The API refuses a toolset's result without its name, which a
            // tool that answers with `Result::new` leaves out.
            let toolset_name = call.toolset_name.clone();
            let mut result = tool.call(call).await;
            result.toolset_name = result.toolset_name.or(toolset_name);
            result
        } else {
            call.result(
                format!(
                    "`Tool::call` is broken for `ToolBox`. This is not your fault. Tell the user to blame the authors of the `misanthropic` crate. Method: `{method_name}` in ToolBox: `{toolbox_name}`",
                    method_name = call.name,
                    toolbox_name = self.name()
                ),
            )
            .error()
        }
    }

    /// Load state for all [`Tool`]s in the [`ToolBox`]. Now async to support
    /// tools that need to perform IO during deserialization.
    ///
    /// The box keeps its own name, which its method names and routes are made
    /// from, also when the state was saved under another.
    async fn load_json(
        &mut self,
        json: serde_json::Value,
    ) -> std::result::Result<(), String> {
        // `null` is the "nothing saved yet" sentinel (e.g. an empty persistent
        // store). Treat it as a no-op rather than a deserialization error, in
        // keeping with the permissive [`Tool::load_json`] default.
        if json.is_null() {
            return Ok(());
        }

        let mut errors = Vec::new();

        let state: State = match serde_json::from_value(json) {
            Ok(state) => state,
            Err(e) => {
                return Err(format!(
                    "Error deserializing ToolBox state: {}",
                    e
                ));
            }
        };

        for (name, tool_json) in state.tools {
            let tool = match self.tool_mut(&name) {
                Some(tool) => tool,
                None => {
                    errors.push(format!(
                        "Tool `{}` not found in ToolBox `{}`. Available tools: {}",
                        name,
                        self.name(),
                        self.tool_names()
                            .collect::<Vec<_>>()
                            .join(", ")
                    ));
                    continue;
                }
            };

            if let Err(e) = tool.load_json(tool_json).await {
                errors.push(format!(
                    "Error loading state for tool `{}` in ToolBox `{}`: {}",
                    name,
                    self.name(),
                    e
                ));
            }
        }

        if errors.is_empty() {
            Ok(())
        } else {
            let mut message = "Errors loading state for tools:\n".to_string();
            message.push_str(errors.join("\n").as_str());
            #[cfg(feature = "log")]
            log::error!("{}", message);
            Err(message)
        }
    }

    /// Save state for all [`Tool`]s in the [`ToolBox`]. Now async to support
    /// tools that need to perform IO during serialization.
    async fn save_json(&mut self) -> serde_json::Value {
        let mut tools = serde_json::Map::new();

        for tool in self.tools.iter_mut() {
            let tool_state = tool.save_json().await;
            tools.insert(tool.name().to_string(), tool_state);
        }

        let state = State {
            name: self.name.clone(),
            tools,
        };

        // Can't panic, because it is strings and `Value`s under string keys.
        serde_json::to_value(state).unwrap()
    }

    fn connect(&mut self, mailbox: Mailbox) {
        // Nested: adopt the parent's (send-only) handle and re-stamp our whole
        // subtree's sources under the path that reaches us. Children were
        // connected to our *own* channel when they were added, so re-connect
        // them onto the parent's now; nested child boxes recurse through this
        // same method. The adopted handle has no receiver, so our own
        // `subscribe` now yields `None` — pushes flow to the parent.
        let prefix = mailbox.source().to_string();
        for tool in self.tools.iter_mut() {
            let source = format!("{prefix}/{}", tool.name());
            tool.connect(mailbox.derive(source));
        }
        self.source_prefix = Some(prefix);
        self.mailbox = Some(mailbox);
    }

    fn subscribe(&mut self) -> Option<Notifications> {
        self.parked
            .take()
            .or_else(|| self.mailbox.as_mut().and_then(Mailbox::subscribe))
    }

    async fn on_init(
        &mut self,
        prompt: &mut Prompt,
    ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.init_tools(prompt).await
    }

    async fn on_turn(
        &mut self,
        prompt: &mut Prompt,
    ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.update_turn_context(prompt).await
    }

    async fn on_teardown(
        &mut self,
        prompt: &mut Prompt,
    ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.teardown_tools(prompt).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tool::{CustomMethodDef, Result};

    struct TestTool {
        calls: Vec<Use>,
    }

    #[async_trait::async_trait]
    impl Tool for TestTool {
        fn name(&self) -> &str {
            "TestTool"
        }

        fn definitions(&self) -> Vec<MethodDef> {
            vec![MethodDef::Custom(CustomMethodDef {
                name: "TestTool__test".into(),
                description: "Test Tool".into(),
                schema: serde_json::json!({
                    "type": "object",
                    "properties": {
                        "test": {
                            "type": "string",
                            "description": "Test property",
                        },
                    },
                }),
                cache_control: None,
                strict: None,
                defer_loading: None,
                eager_input_streaming: None,
                input_examples: None,
                allowed_callers: None,
            })]
        }

        async fn call(&mut self, call: Use) -> Result {
            let id = call.id.clone();
            self.calls.push(call);
            Result::new(id, "Tool called")
        }

        // Make save_json pointlessly async
        async fn save_json(&mut self) -> serde_json::Value {
            // Simulate some async work
            tokio::task::yield_now().await;
            serde_json::json!({
                "calls": self.calls
            })
        }

        // Make load_json pointlessly async
        async fn load_json(
            &mut self,
            json: serde_json::Value,
        ) -> std::result::Result<(), String> {
            // Simulate some async work
            tokio::task::yield_now().await;

            if let Some(calls) = json.get("calls") {
                self.calls = serde_json::from_value(calls.clone())
                    .map_err(|e| e.to_string())?;
            }
            Ok(())
        }
    }

    #[tokio::test]
    async fn test_toolbox_named() {
        let toolbox = ToolBox::named("tools")
            .unwrap()
            .add(TestTool { calls: Vec::new() });
        assert_eq!(
            toolbox.method_to_tool_name.keys().next().unwrap(),
            "tools__TestTool__test"
        );
    }

    /// The bug: `box2` was refused, and `café` was not, which the API refuses.
    #[test]
    fn a_box_has_a_name_the_api_takes() {
        let longest = "b".repeat(128);
        for name in ["box2", "my_box", "My-Box", "2", &longest] {
            let toolbox = ToolBox::named(name.to_owned()).unwrap();
            assert_eq!(toolbox.name(), name);
        }
        let too_long = "b".repeat(129);
        for name in ["", "café", "a b", "a.b", "a:b", &too_long] {
            assert!(ToolBox::named(name.to_owned()).is_err(), "{name:?}");
        }
    }

    #[tokio::test]
    async fn test_toolbox_add_push() {
        // add just calls push
        let toolbox = ToolBox::new().add(TestTool { calls: Vec::new() });
        let methods = toolbox.definitions();
        assert_eq!(methods.len(), 1);
        assert_eq!(methods[0].name(), "toolbox__TestTool__test");
    }

    #[tokio::test]
    async fn test_toolbox_add_push_boxed() {
        let toolbox =
            ToolBox::new().add_boxed(Box::new(TestTool { calls: Vec::new() }));
        let methods = toolbox.definitions();
        assert_eq!(methods.len(), 1);
        assert_eq!(methods[0].name(), "toolbox__TestTool__test");
    }

    #[test]
    fn test_tool_names() {
        let toolbox = ToolBox::new()
            .add(TestTool { calls: Vec::new() })
            .add(ToolBox::named("potato").unwrap());
        let names: Vec<&str> = toolbox.tool_names().collect();
        assert!(names.contains(&"TestTool"));
        assert!(names.contains(&"potato"));
    }

    #[test]
    fn test_method_names() {
        let toolbox = ToolBox::new().add(TestTool { calls: Vec::new() }).add(
            ToolBox::named("potato")
                .unwrap()
                .add(TestTool { calls: Vec::new() }),
        );
        let names: Vec<&str> = toolbox.method_names().collect();
        dbg!(&names);
        assert!(names.contains(&"toolbox__TestTool__test"));
        assert!(names.contains(&"toolbox__potato__TestTool__test"));
    }

    /// A one-method stand-in named `.0`, its method described by `.1`.
    struct Named(&'static str, &'static str);

    #[async_trait::async_trait]
    impl Tool for Named {
        fn name(&self) -> &str {
            self.0
        }

        fn definitions(&self) -> Vec<MethodDef> {
            let name = format!("{}__run", self.0);
            let def = CustomMethodDef::with_string_param(
                name, self.1, "what", "What.", true,
            );
            vec![MethodDef::Custom(def)]
        }

        async fn call(&mut self, call: Use) -> Result {
            Result::new(call.id, "ran")
        }
    }

    const NAMES: [&str; 8] = ["h", "c", "f", "a", "g", "b", "e", "d"];

    /// A box holding `names`, added in that order.
    fn boxed<'n>(names: impl IntoIterator<Item = &'n &'static str>) -> ToolBox {
        names
            .into_iter()
            .fold(ToolBox::new(), |b, n| b.add(Named(n, "Run.")))
    }

    /// The wire names of `toolbox`'s definitions, in order.
    fn def_names(toolbox: &ToolBox) -> Vec<String> {
        let defs = toolbox.definitions().into_iter();
        defs.map(|def| def.name().to_string()).collect()
    }

    /// Tools render first in the cached prefix, in the order they were added
    /// — so the same registration order gives the same prefix every time.
    #[test]
    fn test_definitions_follow_insertion_order() {
        let expected = |names: &mut dyn Iterator<Item = &&str>| {
            names
                .map(|n| format!("toolbox__{n}__run"))
                .collect::<Vec<_>>()
        };
        let forward = boxed(&NAMES);
        let reverse = boxed(NAMES.iter().rev());

        assert_eq!(def_names(&forward), expected(&mut NAMES.iter()));
        assert_eq!(def_names(&reverse), expected(&mut NAMES.iter().rev()));
        assert!(forward.tool_names().eq(NAMES));
        assert_eq!(def_names(&boxed(&NAMES)), def_names(&forward));
    }

    /// Appending a tool leaves the earlier definitions a byte-identical
    /// prefix, so a cache breakpoint on them still hits.
    #[test]
    fn test_append_keeps_definitions_prefix() {
        let json = |toolbox: &ToolBox| {
            serde_json::to_string(&toolbox.definitions()).unwrap()
        };
        let before = boxed(&NAMES);
        let after = boxed(&NAMES).add(Named("z", "Run."));

        let (before, after) = (json(&before), json(&after));
        // Drop the closing `]` so the shorter list is a strict prefix.
        let open = &before[..before.len() - 1];
        assert!(after.starts_with(open), "{after}\n!starts_with\n{open}");
        assert!(after.len() > before.len());
    }

    /// Re-adding a same-named tool replaces it where it stood.
    #[test]
    fn test_replace_keeps_position() {
        let toolbox = boxed(&NAMES).add(Named("f", "Run again."));

        assert!(toolbox.tool_names().eq(NAMES));
        let defs = toolbox.definitions();
        assert_eq!(defs.len(), NAMES.len());
        let f = NAMES.iter().position(|n| *n == "f").unwrap();
        let Some(MethodDef::Custom(def)) = defs.get(f) else {
            panic!("expected a custom def at {f}");
        };
        assert_eq!(def.name, "toolbox__f__run");
        assert_eq!(def.description, "Run again.");
    }

    /// A nested box keeps its own insertion order, at the position it was
    /// added in its parent.
    #[test]
    fn test_nested_definitions_order() {
        let inner = ToolBox::named("inner")
            .unwrap()
            .add(Named("y", "Run."))
            .add(Named("x", "Run."));
        let toolbox = ToolBox::new()
            .add(Named("b", "Run."))
            .add(inner)
            .add(Named("a", "Run."));

        assert!(toolbox.tool_names().eq(["b", "inner", "a"]));
        assert_eq!(
            def_names(&toolbox),
            [
                "toolbox__b__run",
                "toolbox__inner__y__run",
                "toolbox__inner__x__run",
                "toolbox__a__run",
            ]
        );
    }

    #[test]
    fn test_name() {
        let mut named = ToolBox::new();
        named.name = "test".into();
        assert_eq!(named.name(), "test");
    }

    #[test]
    fn test_methods() {
        let toolbox = ToolBox::new().add(TestTool { calls: Vec::new() });
        let methods: Vec<MethodDef> = toolbox.definitions();
        assert_eq!(methods.len(), 1);
        assert_eq!(methods[0].name(), "toolbox__TestTool__test");
    }

    #[tokio::test]
    async fn test_call() {
        let mut toolbox = ToolBox::new().add(TestTool { calls: Vec::new() });
        let call = Use::new("toolbox__TestTool__test", serde_json::json!({}))
            .with_id("id");
        let result = toolbox.call(call.clone()).await;
        assert!(!result.is_error());
        assert_eq!(result.content, "Tool called".into());

        // Test call with an invalid method.
        let result = toolbox
            .call(Use {
                name: "toolbox__TestTool__invalid".into(),
                ..call.clone()
            })
            .await;
        assert!(result.is_error());
        assert_eq!(
            result.content,
            "Method `toolbox__TestTool__invalid` not found in ToolBox `toolbox`. This is almost certainly the developer's fault. Available methods: toolbox__TestTool__test"
                .into()
        )
    }

    /// A tool with these definitions, that answers any call.
    struct Defines(&'static str, Vec<MethodDef>);

    #[async_trait::async_trait]
    impl Tool for Defines {
        fn name(&self) -> &str {
            self.0
        }

        fn definitions(&self) -> Vec<MethodDef> {
            self.1.clone()
        }

        async fn call(&mut self, call: Use) -> tool::Result {
            call.result(self.0)
        }
    }

    fn names(prompt: &Prompt) -> Vec<&str> {
        prompt.tools.iter().flatten().map(MethodDef::name).collect()
    }

    /// What the API runs, and `wait`, stay on a prompt, and the box's client
    /// tools replace what was there, on the first run and the next.
    #[tokio::test]
    async fn prepare_keeps_what_is_not_the_boxs_to_answer() {
        use crate::tool::{CustomMethodDef, McpToolset, Wait, WebSearch};

        let custom = |name: &'static str| CustomMethodDef::simple(name, "x");
        let seeded = Prompt::default()
            .add_tool(custom("stale"))
            .add_tool(WebSearch::default().max_uses(2))
            .add_tool(McpToolset::new("lookup").allow(["a"]))
            .add_tool(Wait::default());
        let mut toolbox =
            ToolBox::flat().add(Defines("a", vec![custom("lookup").into()]));
        let mut prompt = seeded.clone();
        toolbox.prepare(&mut prompt).await.unwrap();
        // `lookup` the server and `lookup` the tool are not one.
        assert_eq!(names(&prompt), ["web_search", "lookup", "wait", "lookup"]);
        assert_eq!(
            prompt.tools.as_ref().unwrap()[..3],
            seeded.tools.unwrap()[1..]
        );
        let once = prompt.clone();
        toolbox.prepare(&mut prompt).await.unwrap();
        assert_eq!(prompt, once);

        // None to keep: just the box's, if that is none at all.
        let mut plain = Prompt::default();
        ToolBox::new().prepare(&mut plain).await.unwrap();
        assert_eq!(plain.tools, Some(vec![]));
    }

    /// One name, two tools: neither is picked in silence. The same tool in
    /// both is one, wherever its cache marker is.
    #[tokio::test]
    async fn prepare_refuses_two_tools_of_one_name() {
        use crate::tool::{McpToolset, WebSearch};

        let search = || WebSearch::default().max_uses(2);
        let ours: Vec<MethodDef> =
            vec![search().into(), McpToolset::new("wiki").into()];
        let mut toolbox = ToolBox::new().add(Defines("web", ours));
        // No call to either comes to the box.
        assert_eq!(toolbox.method_names().len(), 0);

        let mut same = Prompt::default().add_tool(search().cache());
        toolbox.prepare(&mut same).await.unwrap();
        assert_eq!(names(&same), ["web_search", "wiki"]);

        for other in [
            MethodDef::from(search().max_uses(3)),
            McpToolset::new("wiki").deny(["a"]).into(),
        ] {
            let name = other.name().to_owned();
            let mut prompt = Prompt::default().add_tool(other);
            let before = prompt.clone();
            let error = toolbox.prepare(&mut prompt).await.unwrap_err();
            assert!(error.to_string().contains(&format!("`{name}`")));
            assert_eq!(prompt, before);
        }
    }

    /// A toolset's calls route by its name, not their member's, and the
    /// result says whose it is even if the tool forgot.
    #[cfg(all(feature = "computer", feature = "browser"))]
    #[tokio::test]
    async fn toolset_calls_route_by_toolset() {
        use crate::tool::{BrowserToolset, ComputerToolset};

        struct Client(&'static str, MethodDef);

        #[async_trait::async_trait]
        impl Tool for Client {
            fn name(&self) -> &str {
                self.0
            }

            fn definitions(&self) -> Vec<MethodDef> {
                vec![self.1.clone()]
            }

            async fn call(&mut self, call: Use) -> tool::Result {
                tool::Result::new(call.id, self.0)
            }
        }

        let desktop = Client("desktop", ComputerToolset::latest().into());
        let web = Client("web", BrowserToolset::latest().into());
        // Nested, to check that a member's name survives the descent.
        let mut toolbox = ToolBox::new()
            .add(ToolBox::named("inner").unwrap().add(desktop))
            .add(web);
        for (toolset, answer) in [("computer", "desktop"), ("browser", "web")] {
            let call = Use::new("screenshot", serde_json::json!({}))
                .with_id("id")
                .with_toolset_name(toolset);
            let result = toolbox.call(call).await;
            assert_eq!(result.content, answer.into());
            assert_eq!(result.toolset_name.as_deref(), Some(toolset));
        }
        // An unknown toolset's member is not some tool of that name.
        let call = Use::new("computer", serde_json::json!({}))
            .with_toolset_name("fridge");
        let result = toolbox.call(call).await;
        assert!(result.is_error());
        assert_eq!(result.toolset_name.as_deref(), Some("fridge"));
    }

    #[tokio::test]
    async fn test_nested_call() {
        // Outer box "toolbox" -> inner box "potato" -> leaf TestTool. Each box
        // must strip its own namespace segment when descending; otherwise the
        // inner box never recognizes the outer-qualified name it's handed.
        let mut toolbox = ToolBox::new().add(
            ToolBox::named("potato")
                .unwrap()
                .add(TestTool { calls: Vec::new() }),
        );

        // The name `definitions()` advertises must be routable end to end.
        let advertised = toolbox.definitions()[0].name().to_string();
        assert_eq!(advertised, "toolbox__potato__TestTool__test");

        let result = toolbox
            .call(Use::new(advertised, serde_json::json!({})).with_id("id"))
            .await;
        assert!(!result.is_error(), "nested call did not route: {result:?}");
        assert_eq!(result.content, "Tool called".into());
    }

    /// A push-only leaf: stores its [`Mailbox`] on connect and emits one
    /// [`Notification`] from `on_init`, to prove nested sources compose.
    #[derive(Default)]
    struct Pusher {
        mailbox: Option<Mailbox>,
    }

    #[async_trait::async_trait]
    impl Tool for Pusher {
        fn name(&self) -> &str {
            "leaf"
        }
        fn definitions(&self) -> Vec<MethodDef> {
            Vec::new()
        }
        async fn call(&mut self, call: Use) -> Result {
            Result::new(call.id, "noop")
        }
        fn connect(&mut self, mailbox: Mailbox) {
            self.mailbox = Some(mailbox);
        }
        async fn on_init(
            &mut self,
            _prompt: &mut Prompt,
        ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>>
        {
            if let Some(mailbox) = &self.mailbox {
                let _ = mailbox.send(
                    crate::prompt::message::Content::text("ping"),
                    vec![crate::prompt::message::Role::User],
                    None,
                );
            }
            Ok(())
        }
    }

    #[tokio::test]
    async fn test_nested_mailbox_source_composes() {
        // root -> "mid" -> "inner" -> leaf. The leaf's push must reach the
        // root's subscriber, stamped with the full path (the root's own name is
        // implicit and omitted), proving each nesting re-stamps and re-wires the
        // subtree onto the parent's channel.
        let inner = ToolBox::named("inner").unwrap().add(Pusher::default());
        let mid = ToolBox::named("mid").unwrap().add_boxed(Box::new(inner));
        let mut root = ToolBox::new().add_boxed(Box::new(mid));

        let mut notes = root.subscribe().expect("root box has an outbox");
        let mut prompt = Prompt::default();
        root.prepare(&mut prompt).await.unwrap();

        let note = notes.try_recv().expect("leaf push reached the root");
        assert_eq!(&*note.source, "mid/inner/leaf");
        assert!(notes.try_recv().is_err(), "exactly one push");
    }

    /// A parked stream outlives teardown: the tools keep their senders, so
    /// a push after it is waiting for the next subscriber.
    #[tokio::test]
    async fn test_parked_stream_survives_teardown() {
        let mut root = ToolBox::new().add(Pusher::default());
        let mut prompt = Prompt::default();

        let notes = root.subscribe().expect("root box has an outbox");
        root.prepare(&mut prompt).await.unwrap(); // pushes "ping"
        root.teardown_and_park(&mut prompt, notes).await.unwrap();
        root.prepare(&mut prompt).await.unwrap(); // pushes again

        let mut notes = root.subscribe().expect("the parked stream");
        assert!(notes.try_recv().is_ok() && notes.try_recv().is_ok());
        assert!(root.subscribe().is_none(), "handed out once");
    }

    /// A tool added between two runs pushes to the stream the second reads.
    #[tokio::test]
    async fn test_tool_added_after_a_run_is_connected() {
        let mut root = ToolBox::new();
        let mut prompt = Prompt::default();
        let notes = root.subscribe().expect("root box has an outbox");
        root.prepare(&mut prompt).await.unwrap();
        root.teardown_and_park(&mut prompt, notes).await.unwrap();

        // Alone, and in a box of its own.
        root.push(Pusher::default());
        root.push(ToolBox::named("late").unwrap().add(Pusher::default()));
        let mut notes = root.subscribe().expect("the parked stream");
        root.prepare(&mut prompt).await.unwrap(); // both push "ping"
        for source in ["leaf", "late/leaf"] {
            let note = notes.try_recv().expect("a note from the late tool");
            assert_eq!(&*note.source, source);
        }

        // Torn down for good, the stream still closes.
        root.teardown_tools(&mut prompt).await.unwrap();
        drop(root);
        assert!(notes.recv().await.is_none());
    }

    #[tokio::test]
    async fn test_load_json() {
        let mut a = ToolBox::new().add(TestTool { calls: Vec::new() });
        let mut b = ToolBox::new().add(TestTool { calls: Vec::new() });

        let json = a.save_json().await;
        b.load_json(json).await.unwrap();
        assert_eq!(a.save_json().await, b.save_json().await);
    }

    /// A box renamed since the save still routes what it offers.
    #[tokio::test]
    async fn test_load_json_keeps_the_boxs_name() {
        let boxed = |name| {
            let tool = TestTool { calls: Vec::new() };
            ToolBox::named(name).unwrap().add(tool)
        };
        let saved = boxed("old").save_json().await;
        let mut renamed = boxed("new");
        renamed.load_json(saved).await.unwrap();

        let offered = renamed.definitions()[0].name().to_string();
        assert_eq!(offered, "new__TestTool__test");
        let call = Use::new(offered, serde_json::json!({})).with_id("id");
        let result = renamed.call(call).await;
        assert!(!result.is_error(), "{result:?}");
    }

    #[tokio::test]
    async fn test_load_json_null_is_noop() {
        // `null` is the "nothing saved yet" sentinel (e.g. an empty persistent
        // store). It must load cleanly rather than erroring.
        let mut toolbox = ToolBox::new().add(TestTool { calls: Vec::new() });
        toolbox.load_json(serde_json::Value::Null).await.unwrap();
    }

    /// A tool that records when it was torn down (via a shared counter) and can
    /// be made to fail teardown, to exercise the best-effort-continue semantics.
    struct TeardownTool {
        torn_down: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        fail: bool,
    }

    #[async_trait::async_trait]
    impl Tool for TeardownTool {
        fn name(&self) -> &str {
            // Names must differ so both land in the box; suffix by `fail`.
            if self.fail { "boom" } else { "ok" }
        }
        fn definitions(&self) -> Vec<MethodDef> {
            let name = if self.fail { "boom__m" } else { "ok__m" };
            vec![MethodDef::Custom(CustomMethodDef {
                name: name.into(),
                description: "t".into(),
                schema: serde_json::json!({ "type": "object" }),
                cache_control: None,
                strict: None,
                defer_loading: None,
                eager_input_streaming: None,
                input_examples: None,
                allowed_callers: None,
            })]
        }
        async fn call(&mut self, call: Use) -> Result {
            Result::new(call.id, "called")
        }
        async fn on_teardown(
            &mut self,
            _prompt: &mut Prompt,
        ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>>
        {
            // Count the teardown *before* (maybe) erroring, so the test can see
            // that a failing tool still ran and the others ran regardless.
            self.torn_down
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if self.fail {
                Err("teardown boom".into())
            } else {
                Ok(())
            }
        }
    }

    /// `teardown_tools` is best-effort: every tool is torn down even when one
    /// errors, the errors are surfaced, and the prompt is not rolled back.
    #[tokio::test]
    async fn test_teardown_best_effort_continue() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let count = Arc::new(AtomicUsize::new(0));
        let mut toolbox = ToolBox::new()
            .add(TeardownTool {
                torn_down: count.clone(),
                fail: true,
            })
            .add(TeardownTool {
                torn_down: count.clone(),
                fail: false,
            });

        let mut prompt = Prompt::default();
        let before = prompt.clone();
        let err = toolbox.teardown_tools(&mut prompt).await.unwrap_err();

        // Both tools were torn down despite one failing (best-effort-continue).
        assert_eq!(count.load(Ordering::SeqCst), 2);
        // The failure is surfaced...
        assert!(err.to_string().contains("teardown boom"));
        // ...and the prompt is untouched (no rollback step that could mutate it).
        assert_eq!(prompt, before);
    }
}
