//! Make one HTTPS request with the [`Client`]'s own TLS setup. No API key.
//!
//! A check that TLS works where the binary will run, such as a `FROM scratch`
//! container with no certificate store: the roots are compiled in.
//!
//! ```sh
//! cargo build --example https_get --release \
//!     --target x86_64-unknown-linux-musl
//! ```

use misanthropic::Client;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let url = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "https://example.com".into());

    // A placeholder key, and `inner` rather than `get_raw`: the key must not
    // go to a server that isn't Anthropic's.
    let client = Client::new("x".repeat(108))?;
    let response = client.inner.get(url).send().await?;

    println!("{:?} {}", response.version(), response.status());

    Ok(())
}
