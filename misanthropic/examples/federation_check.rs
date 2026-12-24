//! Example: check a [Workload Identity Federation] setup of yours, with **one
//! real token exchange and one tiny request**.
//!
//! Set up an issuer, a service account and a rule [in the Console], and write
//! a file that says which:
//!
//! ```json
//! {
//!   "federation_rule_id": "fdrl_...",
//!   "organization_id": "00000000-0000-0000-0000-000000000000",
//!   "identity_token_file": "/path/to/a/fresh.jwt",
//!   "workspace_id": "wrkspc_...",
//!   "service_account_id": "svac_..."
//! }
//! ```
//!
//! The last two can be left out. No secret goes in it: the identity token
//! stays in its own file. One that has a `jti` is good for a single run.
//!
//! ```sh
//! # Says what it would do, and stops:
//! cargo run -p misanthropic --example federation_check -- setup.json
//! # Does it:
//! cargo run -p misanthropic --example federation_check -- setup.json --yes
//! ```
//!
//! It never prints a token, nor anything of the file but the rule's id and the
//! path, and neither if it could be a token. It is for a person to run, and refuses to in CI.
//!
//! [Workload Identity Federation]: <https://platform.claude.com/docs/en/manage-claude/workload-identity-federation>
//! [in the Console]: <https://platform.claude.com/keys/workload-identity>

use std::{path::PathBuf, process::ExitCode};

use clap::Parser;
use misanthropic::{
    Client, Federation, Id, Prompt, WorkspaceId,
    credential::{AccessToken, BoxError, Source},
    federation::{
        FederationRuleId, IdentityToken, OrganizationId, ServiceAccountId,
    },
};
use serde::Deserialize;

/// Make one token exchange and one tiny request.
#[derive(Parser, Debug)]
#[command(version, about)]
struct Cli {
    /// The JSON file that says which rule, organization and identity token.
    config: PathBuf,

    /// Do it, rather than say what would be done.
    #[arg(long)]
    yes: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    federation_rule_id: FederationRuleId,
    organization_id: OrganizationId,
    identity_token_file: PathBuf,
    workspace_id: Option<WorkspaceId>,
    service_account_id: Option<ServiceAccountId>,
}

impl Config {
    /// The config in `json`. An error has no value of it: it may be a token
    /// that ended up in the wrong place.
    fn parse(json: &str) -> Result<Self, String> {
        let config: Self = serde_json::from_str(json).map_err(|error| {
            format!(
                "the config is not as it should be, at line {} column {}",
                error.line(),
                error.column()
            )
        })?;
        let rule = config.federation_rule_id.as_str();
        let valid = rule.strip_prefix("fdrl_").is_some_and(|id| {
            id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric())
        });
        if !valid {
            return Err("federation_rule_id is not a `fdrl_` id".into());
        }
        Ok(config)
    }

    fn identity(&self) -> IdentityToken {
        IdentityToken::file(&self.identity_token_file)
    }

    /// What is about to be done.
    fn plan(&self) -> Result<String, BoxError> {
        let identity = self.identity();
        let Some(path) = identity.path() else {
            return Err(
                "identity_token_file looks like a token, not a path".into()
            );
        };
        let url = reqwest::Url::parse(Federation::TOKEN_URL)?;
        Ok(format!(
            "This makes one token exchange at {} under rule {}, with the \
             identity token in {}, and one tiny `messages` request.",
            url.host_str().unwrap_or_default(),
            self.federation_rule_id,
            path.display(),
        ))
    }
}

/// Says what was granted, but for the token.
struct Report(Federation);

#[async_trait::async_trait]
impl Source for Report {
    async fn token(&self) -> Result<AccessToken, BoxError> {
        let token = self.0.token().await?;
        println!("exchange: lifetime {} s", token.lifetime.as_secs());
        println!("exchange: scope {}", shown(token.scope.as_deref()));
        Ok(token)
    }
}

/// What the API says, unless it looks like it has a token in it.
fn shown(value: Option<&str>) -> &str {
    match value {
        None => "(not given)",
        Some(text) if text.contains("sk-ant-") || text.contains("eyJ") => {
            "(left out: it looks like it has a token in it)"
        }
        Some(text) => text,
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    // Before anything is read, and whatever they are set to.
    if let Some(name) = ["CI", "GITHUB_ACTIONS"]
        .into_iter()
        .find(|name| std::env::var_os(name).is_some())
    {
        eprintln!(
            "refused: {name} is set, and this is for a person to run. It \
             makes a real token exchange."
        );
        return ExitCode::FAILURE;
    }
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        // It would quote the argument, which may be a token.
        Err(error) if error.use_stderr() => {
            eprintln!("{}: see --help", error.kind());
            return ExitCode::FAILURE;
        }
        // `--help`, `--version`
        Err(error) => error.exit(),
    };
    match run(cli).await {
        Ok(code) => code,
        // `Display`, which says what to do.
        Err(error) => {
            eprintln!("failed: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn run(cli: Cli) -> Result<ExitCode, BoxError> {
    // The path is not shown, as it may be a token.
    let config = std::fs::read_to_string(&cli.config)
        .map_err(|error| format!("could not read the config: {error}"))?;
    let config = Config::parse(&config)?;
    println!("{}", config.plan()?);
    if !cli.yes {
        println!("Nothing was sent. Add --yes to do it.");
        return Ok(ExitCode::from(2));
    }

    let identity = config.identity();
    let federation = Federation::new(
        config.federation_rule_id,
        config.organization_id,
        identity,
    );
    let federation = match config.workspace_id {
        Some(id) => federation.workspace_id(id),
        None => federation,
    };
    let federation = match config.service_account_id {
        Some(id) => federation.service_account_id(id),
        None => federation,
    };
    let client = Client::from_credential(Report(federation));
    let mut prompt = Prompt::user("Say hi.").model(Id::Haiku45);
    prompt.max_tokens = 16.try_into()?;
    let message = client.message(prompt).await.map_err(|error| {
        let all = error.to_string();
        BoxError::from(shown(Some(&all)))
    })?;
    let meta = message.meta();
    // Any other status is an error.
    println!("message: status 200");
    println!("message: model {}", shown(Some(message.model.name())));
    println!("message: request {}", shown(meta.request_id.as_deref()));
    Ok(ExitCode::SUCCESS)
}

/// `cargo test` leaves these out with the rest of this file: run them with
/// `cargo test -p misanthropic --example federation_check`, which does not run
/// `main`.
#[cfg(test)]
mod tests {
    use super::*;

    const JWT: &str = "eyJhbGciOiJFUzI1NiJ9.eyJzdWIiOiJ0ZXN0In0.c2lnbmF0dXJl";

    fn config(rule: &str, file: &str) -> String {
        format!(
            r#"{{"federation_rule_id": "{rule}", "organization_id": "o",
            "identity_token_file": "{file}"}}"#
        )
    }

    fn plan(json: &str) -> Result<String, String> {
        Config::parse(json)?
            .plan()
            .map_err(|error| error.to_string())
    }

    #[test]
    fn the_plan_says_the_rule_and_the_path() {
        let plan = plan(&config("fdrl_01", "/run/token")).unwrap();
        for part in ["api.anthropic.com", "fdrl_01", "/run/token"] {
            assert!(plan.contains(part), "{plan}");
        }
    }

    /// Wherever it ended up.
    #[test]
    fn a_token_in_the_config_is_not_shown() {
        for json in [
            JWT.into(),
            format!("\"{JWT}\""),
            format!(r#"{{"{JWT}": 1}}"#),
            config(JWT, "/run/token"),
            config("fdrl_01", JWT),
            config("fdrl_01", &format!("/run/{JWT}")),
            config("fdrl_01", &format!("'{JWT}'")),
            config("fdrl_01", &format!("\\\"{JWT}\\\"")),
            config("fdrl_01", &format!("file:{JWT}")),
        ] {
            let error = plan(&json).expect_err("a token is no plan");
            assert!(!JWT.split('.').any(|part| error.contains(part)));
        }
    }
}
