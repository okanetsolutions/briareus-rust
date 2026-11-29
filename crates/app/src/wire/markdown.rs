//! TODO(wire): core::markdown. Inline spans and blocks (`md_inline`, `md_parse`, `md_block_images`,
//! `md_table_source`) from core/markdown.h, for doc.rs.

/// A picture a Markdown block links to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MdImage {
    pub url: String,
    pub alt: String,
}
