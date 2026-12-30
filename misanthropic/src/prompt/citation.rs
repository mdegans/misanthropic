//! [`Citation`]s, returned in response [`Text`] blocks when a [`Document`] or
//! [`SearchResult`] has [citations] enabled, and for web search results.
//!
//! [`Text`]: super::message::Block::Text
//! [`Document`]: super::message::Block::Document
//! [`SearchResult`]: super::message::Block::SearchResult
//! [citations]: <https://platform.claude.com/docs/en/build-with-claude/citations>

use std::{borrow::Cow, ops::Range};

use serde::{Deserialize, Serialize};

use crate::FileId;

/// A [citation] referencing a location in a source document, a
/// [`SearchResult`] or a web page.
///
/// [citation]: <https://platform.claude.com/docs/en/build-with-claude/citations>
/// [`SearchResult`]: super::message::SearchResult
///
/// Each modeled variant has a constructor, for mocks and providers.
#[derive(Clone, Debug, Serialize, Deserialize, Hash, PartialEq)]
#[serde(rename_all = "snake_case", tag = "type")]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum Citation {
    /// Citation from a plain text document (character offsets, 0-indexed,
    /// exclusive end).
    #[non_exhaustive]
    CharLocation {
        /// The exact text being cited.
        cited_text: Cow<'static, str>,
        /// 0-indexed document position in the request.
        document_index: u64,
        /// Title of the cited document. `None` serializes as `null` rather
        /// than being omitted: the API requires this field to be *present*
        /// (`string | null`) on citations sent in a request, so dropping it
        /// breaks multi-turn conversations that echo a prior cited response.
        #[serde(default)]
        document_title: Option<Cow<'static, str>>,
        /// The cited file, when the document came from the
        /// [Files API](crate::files). The API omits it otherwise.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file_id: Option<FileId>,
        /// Start character index (0-indexed, inclusive).
        start_char_index: u64,
        /// End character index (0-indexed, exclusive).
        end_char_index: u64,
    },
    /// Citation from a PDF document (page numbers, 1-indexed,
    /// exclusive end).
    #[non_exhaustive]
    PageLocation {
        /// The exact text being cited.
        cited_text: Cow<'static, str>,
        /// 0-indexed document position in the request.
        document_index: u64,
        /// Title of the cited document. `None` serializes as `null` rather
        /// than being omitted: the API requires this field to be *present*
        /// (`string | null`) on citations sent in a request, so dropping it
        /// breaks multi-turn conversations that echo a prior cited response.
        #[serde(default)]
        document_title: Option<Cow<'static, str>>,
        /// The cited file, when the document came from the
        /// [Files API](crate::files). The API omits it otherwise.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file_id: Option<FileId>,
        /// Start page number (1-indexed, inclusive).
        start_page_number: u64,
        /// End page number (1-indexed, exclusive).
        end_page_number: u64,
    },
    /// Citation from a custom content document (block indices,
    /// 0-indexed, exclusive end).
    #[non_exhaustive]
    ContentBlockLocation {
        /// The exact text being cited.
        cited_text: Cow<'static, str>,
        /// 0-indexed document position in the request.
        document_index: u64,
        /// Title of the cited document. `None` serializes as `null` rather
        /// than being omitted: the API requires this field to be *present*
        /// (`string | null`) on citations sent in a request, so dropping it
        /// breaks multi-turn conversations that echo a prior cited response.
        #[serde(default)]
        document_title: Option<Cow<'static, str>>,
        /// The cited file, when the document came from the
        /// [Files API](crate::files). The API omits it otherwise.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file_id: Option<FileId>,
        /// Start block index (0-indexed, inclusive).
        start_block_index: u64,
        /// End block index (0-indexed, exclusive).
        end_block_index: u64,
    },
    /// Citation from a web search result.
    #[non_exhaustive]
    WebSearchResultLocation {
        /// The exact text being cited.
        cited_text: Cow<'static, str>,
        /// Title of the page, if it has one. Always serialized: the API
        /// requires the field (`string | null`) when a citation is sent back.
        #[serde(default)]
        title: Option<Cow<'static, str>>,
        /// URL of the search result.
        url: Cow<'static, str>,
        /// Encrypted index for the search result.
        encrypted_index: Cow<'static, str>,
    },
    /// Citation from a [`SearchResult`] the caller provided (block indices,
    /// 0-indexed, exclusive end).
    ///
    /// [`SearchResult`]: super::message::SearchResult
    #[non_exhaustive]
    SearchResultLocation {
        /// The full text of the cited blocks, joined.
        cited_text: Cow<'static, str>,
        /// The [`source`](super::message::SearchResult::source) cited.
        source: Cow<'static, str>,
        /// The [`title`](super::message::SearchResult::title) cited. Always
        /// serialized, as the API requires the field (`string | null`).
        #[serde(default)]
        title: Option<Cow<'static, str>>,
        /// 0-indexed position among all the search results in the request,
        /// counted apart from documents.
        search_result_index: u64,
        /// Start block index (0-indexed, inclusive).
        start_block_index: u64,
        /// End block index (0-indexed, exclusive).
        end_block_index: u64,
    },
    /// A citation not yet modeled, preserved verbatim so it round-trips.
    #[serde(untagged)]
    Other(serde_json::Value),
}

impl Citation {
    /// The error that names this citation, if it is an
    /// [`Other`](Self::Other).
    pub(crate) fn unknown(&self) -> Option<crate::response::UnknownError> {
        match self {
            Self::Other(raw) => Some(crate::response::UnknownError::Citation {
                kind: crate::response::unknown::kind_of(raw),
            }),
            _ => None,
        }
    }
}

impl Citation {
    /// A [`CharLocation`](Self::CharLocation): `chars` of a plain text
    /// document.
    pub fn char_location(
        cited_text: impl Into<Cow<'static, str>>,
        document_index: u64,
        document_title: Option<Cow<'static, str>>,
        file_id: Option<FileId>,
        chars: Range<u64>,
    ) -> Self {
        Self::CharLocation {
            cited_text: cited_text.into(),
            document_index,
            document_title,
            file_id,
            start_char_index: chars.start,
            end_char_index: chars.end,
        }
    }

    /// A [`PageLocation`](Self::PageLocation): `pages` of a PDF, counted
    /// from 1.
    pub fn page_location(
        cited_text: impl Into<Cow<'static, str>>,
        document_index: u64,
        document_title: Option<Cow<'static, str>>,
        file_id: Option<FileId>,
        pages: Range<u64>,
    ) -> Self {
        Self::PageLocation {
            cited_text: cited_text.into(),
            document_index,
            document_title,
            file_id,
            start_page_number: pages.start,
            end_page_number: pages.end,
        }
    }

    /// A [`ContentBlockLocation`](Self::ContentBlockLocation): `blocks` of a
    /// custom content document.
    pub fn content_block_location(
        cited_text: impl Into<Cow<'static, str>>,
        document_index: u64,
        document_title: Option<Cow<'static, str>>,
        file_id: Option<FileId>,
        blocks: Range<u64>,
    ) -> Self {
        Self::ContentBlockLocation {
            cited_text: cited_text.into(),
            document_index,
            document_title,
            file_id,
            start_block_index: blocks.start,
            end_block_index: blocks.end,
        }
    }

    /// A [`WebSearchResultLocation`](Self::WebSearchResultLocation). A
    /// made-up `encrypted_index` does for a test, but the API refuses it.
    pub fn web_search_result_location(
        cited_text: impl Into<Cow<'static, str>>,
        title: Option<Cow<'static, str>>,
        url: impl Into<Cow<'static, str>>,
        encrypted_index: impl Into<Cow<'static, str>>,
    ) -> Self {
        Self::WebSearchResultLocation {
            cited_text: cited_text.into(),
            title,
            url: url.into(),
            encrypted_index: encrypted_index.into(),
        }
    }

    /// A [`SearchResultLocation`](Self::SearchResultLocation): `blocks` of
    /// one of your own search results.
    pub fn search_result_location(
        cited_text: impl Into<Cow<'static, str>>,
        source: impl Into<Cow<'static, str>>,
        title: Option<Cow<'static, str>>,
        search_result_index: u64,
        blocks: Range<u64>,
    ) -> Self {
        Self::SearchResultLocation {
            cited_text: cited_text.into(),
            source: source.into(),
            title,
            search_result_index,
            start_block_index: blocks.start,
            end_block_index: blocks.end,
        }
    }

    /// The text being cited. An [unmodeled](Self::Other) citation is read
    /// from its raw `cited_text`, if it has one.
    pub fn cited_text(&self) -> Option<&str> {
        match self {
            Self::CharLocation { cited_text, .. }
            | Self::PageLocation { cited_text, .. }
            | Self::ContentBlockLocation { cited_text, .. }
            | Self::WebSearchResultLocation { cited_text, .. }
            | Self::SearchResultLocation { cited_text, .. } => Some(cited_text),
            Self::Other(value) => value.get("cited_text")?.as_str(),
        }
    }

    /// The cited [file](crate::files), when the document came from one.
    pub fn file_id(&self) -> Option<&FileId> {
        match self {
            Self::CharLocation { file_id, .. }
            | Self::PageLocation { file_id, .. }
            | Self::ContentBlockLocation { file_id, .. } => file_id.as_ref(),
            Self::WebSearchResultLocation { .. }
            | Self::SearchResultLocation { .. }
            | Self::Other(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serde_char_location() {
        let json = r#"{
            "type": "char_location",
            "cited_text": "The grass is green.",
            "document_index": 0,
            "document_title": "My Document",
            "start_char_index": 0,
            "end_char_index": 20
        }"#;

        let citation: Citation = serde_json::from_str(json).unwrap();
        assert!(matches!(
            citation,
            Citation::CharLocation {
                start_char_index: 0,
                end_char_index: 20,
                ..
            }
        ));

        // Round-trip.
        let serialized = serde_json::to_string(&citation).unwrap();
        let deserialized: Citation = serde_json::from_str(&serialized).unwrap();
        assert_eq!(citation, deserialized);
    }

    #[test]
    fn serde_page_location() {
        let json = r#"{
            "type": "page_location",
            "cited_text": "Water is essential for life.",
            "document_index": 1,
            "document_title": "PDF Document",
            "start_page_number": 5,
            "end_page_number": 6
        }"#;

        let citation: Citation = serde_json::from_str(json).unwrap();
        assert!(matches!(
            citation,
            Citation::PageLocation {
                start_page_number: 5,
                end_page_number: 6,
                ..
            }
        ));

        let serialized = serde_json::to_string(&citation).unwrap();
        let deserialized: Citation = serde_json::from_str(&serialized).unwrap();
        assert_eq!(citation, deserialized);
    }

    #[test]
    fn serde_content_block_location() {
        let json = r#"{
            "type": "content_block_location",
            "cited_text": "These are important findings.",
            "document_index": 2,
            "document_title": "Custom Content Document",
            "start_block_index": 0,
            "end_block_index": 1
        }"#;

        let citation: Citation = serde_json::from_str(json).unwrap();
        assert!(matches!(
            citation,
            Citation::ContentBlockLocation {
                start_block_index: 0,
                end_block_index: 1,
                ..
            }
        ));

        let serialized = serde_json::to_string(&citation).unwrap();
        let deserialized: Citation = serde_json::from_str(&serialized).unwrap();
        assert_eq!(citation, deserialized);
    }

    #[test]
    fn serde_web_search_result_location() {
        let json = r#"{
            "type": "web_search_result_location",
            "cited_text": "Some web content.",
            "title": "Web Page",
            "url": "https://example.com",
            "encrypted_index": "abc123"
        }"#;

        let citation: Citation = serde_json::from_str(json).unwrap();
        assert!(matches!(citation, Citation::WebSearchResultLocation { .. }));

        let serialized = serde_json::to_string(&citation).unwrap();
        let deserialized: Citation = serde_json::from_str(&serialized).unwrap();
        assert_eq!(citation, deserialized);
    }

    #[test]
    fn construct_char_location() {
        let citation = Citation::CharLocation {
            cited_text: "hello".into(),
            document_index: 0,
            document_title: Some("doc".into()),
            file_id: None,
            start_char_index: 0,
            end_char_index: 5,
        };
        let _: Citation = citation;
    }

    #[test]
    fn absent_title_serializes_as_null() {
        // The API requires `document_title` to be present on request-side
        // citations (it's `string | null`), so a `None` must serialize as
        // `null`, not be omitted — otherwise echoing a prior cited response
        // back in a multi-turn conversation 400s with "Field required".
        let citation = Citation::CharLocation {
            cited_text: "text".into(),
            document_index: 0,
            document_title: None,
            file_id: None,
            start_char_index: 0,
            end_char_index: 4,
        };
        let value = serde_json::to_value(&citation).unwrap();
        assert!(value.get("document_title").is_some());
        assert!(value["document_title"].is_null());

        // And it round-trips back to `None`.
        let back: Citation = serde_json::from_value(value).unwrap();
        assert!(matches!(
            back,
            Citation::CharLocation {
                document_title: None,
                ..
            }
        ));
    }

    /// The citations of a message, in order.
    fn citations(message: &crate::response::Message) -> Vec<Citation> {
        message
            .inner
            .content
            .iter()
            .filter_map(|block| match block {
                crate::prompt::message::Block::Text { citations, .. } => {
                    citations.clone()
                }
                _ => None,
            })
            .flatten()
            .collect()
    }

    /// Captured live 2026-12-23 (Haiku 4.5): a document from the Files API
    /// is cited with its `file_id`, which an inline document's citations
    /// leave out altogether.
    #[test]
    fn a_file_is_cited_with_its_id() {
        let text = citations(&crate::utils::roundtrip(include_str!(
            "../../test/data/files/document.response.json"
        )));
        assert!(matches!(text[..], [Citation::CharLocation { .. }]));
        assert_eq!(
            text[0].file_id(),
            Some(&"file_01MFPKZ7xm9g7JUdzV7HuHQH".into())
        );
        let streamed = crate::stream::tests::assembled_sse(include_str!(
            "../../test/data/files/document.sse.stream.txt"
        ));
        assert_eq!(citations(&streamed), text);

        let pdf = citations(&crate::utils::roundtrip(include_str!(
            "../../test/data/citations/pdf_file.response.json"
        )));
        assert!(matches!(pdf[..], [Citation::PageLocation { .. }]));
        assert!(pdf[0].file_id().is_some());

        // An image in custom content isn't cited, but counts as a block.
        let inline = citations(&crate::utils::roundtrip(include_str!(
            "../../test/data/citations/content_with_image.response.json"
        )));
        assert!(matches!(
            inline[..],
            [
                Citation::ContentBlockLocation {
                    start_block_index: 0,
                    ..
                },
                Citation::ContentBlockLocation {
                    start_block_index: 2,
                    ..
                },
            ]
        ));
        for citation in &inline {
            assert_eq!(citation.file_id(), None);
            let wire = serde_json::to_value(citation).unwrap();
            assert!(wire.get("file_id").is_none());
        }
    }

    /// Captured live 2026-12-23 (Haiku 4.5).
    #[test]
    fn a_search_result_is_cited_by_source() {
        let cited = citations(&crate::utils::roundtrip(include_str!(
            "../../test/data/citations/search_result.response.json"
        )));
        assert_eq!(
            cited,
            [Citation::SearchResultLocation {
                cited_text: "The ground on planet Zorblax is orange.".into(),
                source: "kb://zorblax".into(),
                title: Some("Zorblax facts".into()),
                search_result_index: 0,
                start_block_index: 1,
                end_block_index: 2,
            }]
        );
        let streamed = crate::stream::tests::assembled_sse(include_str!(
            "../../test/data/citations/search_result.sse.stream.txt"
        ));
        assert_eq!(citations(&streamed), cited);
    }

    /// Every event of the captured streams round-trips exactly.
    #[test]
    fn captured_streams_round_trip() {
        for sse in [
            include_str!("../../test/data/files/document.sse.stream.txt"),
            include_str!("../../test/data/files/image.sse.stream.txt"),
            include_str!(
                "../../test/data/files/container_upload.sse.stream.txt"
            ),
            include_str!(
                "../../test/data/citations/search_result.sse.stream.txt"
            ),
        ] {
            let jsonl = crate::stream::tests::sse_jsonl(sse);
            crate::utils::roundtrip_sse(&jsonl).assert_round_trips();
        }
    }

    /// A citation type the crate doesn't know neither fails the response
    /// nor loses anything on the way back.
    #[test]
    fn an_unmodeled_citation_round_trips() {
        let citation: Citation = crate::utils::roundtrip(
            r#"{"type":"future_location","cited_text":"Hm.","at":[1,2]}"#,
        );
        assert!(matches!(citation, Citation::Other(_)));
        assert_eq!(citation.cited_text(), Some("Hm."));
        assert_eq!(citation.file_id(), None);
    }

    /// End-to-end citations check against the live API.
    ///
    /// The document states counterfactual "facts" (a purple sky, orange
    /// ground) so the *only* way for the model to answer correctly is to read
    /// and cite the document — a grass-is-green example could be answered from
    /// training data, telling us nothing about whether citations actually
    /// round-tripped.
    #[cfg(feature = "client")]
    #[tokio::test]
    #[ignore = "This test requires a real API key."]
    async fn live_text_document_returns_citation() {
        use crate::{
            Client, Prompt,
            prompt::message::{Block, DocumentSource, Role},
        };

        const DOC: &str = "The sky on planet Zorblax is purple. \
                           The ground on planet Zorblax is orange.";

        let key = crate::utils::load_api_key().await;
        let client = Client::new(key).unwrap();

        let prompt = Prompt::default()
            .add_message((
                Role::User,
                vec![
                    Block::document_with_citations(DocumentSource::from_text(
                        DOC,
                    )),
                    Block::text(
                        "What color is the sky on planet Zorblax? \
                         Answer in one short sentence.",
                    ),
                ],
            ))
            .unwrap();

        let message = crate::utils::retry_transient(
            "live_text_document_returns_citation",
            || client.message(&prompt),
        )
        .await
        .unwrap();

        // The answer must be grounded in the document, not world knowledge.
        assert!(
            message.to_string().to_lowercase().contains("purple"),
            "expected 'purple' in response: {message}"
        );

        // At least one response text block should carry a `CharLocation`
        // citation quoting the purple sentence from our plain-text document.
        let cited = message.inner.content.iter().any(|block| {
            matches!(
                block,
                Block::Text {
                    citations: Some(cs),
                    ..
                } if cs.iter().any(|c| matches!(
                    c,
                    Citation::CharLocation { cited_text, .. }
                        if cited_text.to_lowercase().contains("purple")
                ))
            )
        });
        assert!(
            cited,
            "expected a CharLocation citation quoting the document: \
             {message:#?}"
        );
    }

    /// Same as [`live_text_document_returns_citation`] but for the PDF path: a
    /// base64-encoded [`DocumentSource`] should produce a [`PageLocation`]
    /// citation. The fixture (`test/data/zorblax.pdf`) carries the same
    /// counterfactual "facts" so a correct answer can only come from the doc.
    ///
    /// [`PageLocation`]: Citation::PageLocation
    #[cfg(feature = "client")]
    #[tokio::test]
    #[ignore = "This test requires a real API key."]
    async fn live_pdf_document_returns_page_citation() {
        use crate::{
            Client, Prompt,
            prompt::message::{Block, DocumentSource, Role},
        };

        const PDF: &str =
            concat!(env!("CARGO_MANIFEST_DIR"), "/test/data/zorblax.pdf");

        let key = crate::utils::load_api_key().await;
        let client = Client::new(key).unwrap();

        let source = DocumentSource::from_file(PDF).unwrap();
        let prompt = Prompt::default()
            .add_message((
                Role::User,
                vec![
                    Block::document_with_citations(source),
                    Block::text(
                        "What are the two moons of planet Zorblax named? \
                         Answer in one short sentence.",
                    ),
                ],
            ))
            .unwrap();

        let message = crate::utils::retry_transient(
            "live_pdf_document_returns_page_citation",
            || client.message(&prompt),
        )
        .await
        .unwrap();

        // Grounded in the PDF, not world knowledge.
        let answer = message.to_string().to_lowercase();
        assert!(
            answer.contains("pim") && answer.contains("wassel"),
            "expected the moon names in response: {message}"
        );

        // A PDF cites by page, so expect a `PageLocation`.
        let cited = message.inner.content.iter().any(|block| {
            matches!(
                block,
                Block::Text {
                    citations: Some(cs),
                    ..
                } if cs.iter().any(|c| matches!(
                    c,
                    Citation::PageLocation { cited_text, .. }
                        if cited_text.to_lowercase().contains("pim")
                ))
            )
        });
        assert!(
            cited,
            "expected a PageLocation citation quoting the PDF: {message:#?}"
        );
    }

    /// Regression for a multi-turn round-trip: echoing a prior assistant turn
    /// that carries an untitled citation back into the next request must not
    /// drop `document_title`. Previously this 400'd with
    /// `citations.0.page_location.document_title: Field required`.
    #[cfg(feature = "client")]
    #[tokio::test]
    #[ignore = "This test requires a real API key."]
    async fn live_multi_turn_echoes_untitled_citation() {
        use crate::{
            Client, Prompt,
            prompt::message::{Block, DocumentSource, Message, Role},
        };

        const PDF: &str =
            concat!(env!("CARGO_MANIFEST_DIR"), "/test/data/zorblax.pdf");

        let key = crate::utils::load_api_key().await;
        let client = Client::new(key).unwrap();

        let source = DocumentSource::from_file(PDF).unwrap();
        let prompt = Prompt::default()
            .add_message((
                Role::User,
                vec![
                    Block::document_with_citations(source),
                    Block::text("What color is the sky on planet Zorblax?"),
                ],
            ))
            .unwrap();

        // First turn: the model cites the PDF. Our fixture has no title, so
        // the returned citation's `document_title` is `None` — the exact shape
        // that broke the round-trip.
        let first = crate::utils::retry_transient(
            "live_multi_turn_echoes_untitled_citation:first",
            || client.message(&prompt),
        )
        .await
        .unwrap();
        let assistant: Message = Message::from(first);

        // Second turn: echo the cited assistant turn back, then follow up.
        let prompt = prompt
            .add_message(assistant)
            .unwrap()
            .add_message((Role::User, "And what are its two moons named?"))
            .unwrap();

        let second = crate::utils::retry_transient(
            "live_multi_turn_echoes_untitled_citation:second",
            || client.message(&prompt),
        )
        .await
        .unwrap();
        let answer = second.to_string().to_lowercase();
        assert!(
            answer.contains("pim") && answer.contains("wassel"),
            "expected the moon names in the follow-up answer: {second}"
        );
    }
}
