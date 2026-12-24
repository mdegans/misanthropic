//! `#[call_id]` is for a `#[method]`: no call runs anything else.
#![allow(unused)]
use misanthropic::prompt::message::Content;
use misanthropic::tool::tool;

struct Bad;

#[tool]
impl Bad {
    #[on_init]
    async fn start(
        &mut self,
        #[call_id] id: std::borrow::Cow<'static, str>,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        Ok(())
    }
}

fn main() {}
