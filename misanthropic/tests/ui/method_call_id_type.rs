//! A `#[call_id]` parameter is a `Cow<'static, str>`, and the error says which
//! parameter isn't.
#![allow(unused)]
use misanthropic::prompt::message::Content;
use misanthropic::tool::tool;

struct Bad;

#[derive(serde::Deserialize, schemars::JsonSchema)]
struct Args {}

#[tool]
impl Bad {
    /// An id is not a `String`.
    #[method]
    async fn oops(
        &mut self,
        args: Args,
        #[call_id] id: String,
    ) -> Result<Content, Content> {
        Ok(id.into())
    }
}

fn main() {}
