//! A `#[method]` fn takes at most one `#[call_id]` parameter.
#![allow(unused)]
use misanthropic::prompt::message::Content;
use misanthropic::tool::tool;

struct Bad;

#[tool]
impl Bad {
    /// One call has one id.
    #[method]
    async fn oops(
        &mut self,
        args: String,
        #[call_id] a: std::borrow::Cow<'static, str>,
        #[call_id] b: std::borrow::Cow<'static, str>,
    ) -> Result<Content, Content> {
        Ok("".into())
    }
}

fn main() {}
