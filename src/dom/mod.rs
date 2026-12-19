//! Rust-authoritative DOM core.
//!
//! This module is the first milestone of the shared DOM/layout rewrite. It is
//! intentionally independent of the existing JavaScript mock DOM: the new core
//! can be tested in isolation and later becomes the owner that QuickJS bindings
//! wrap. The live engine is not switched over yet.
//!
//! Design:
//! - Arena storage with generational [`NodeId`]s.
//! - Stable document identity; cross-document ids are rejected.
//! - Tree invariants (single parent, no cycles, document child restrictions).
//! - Revision-based mutation tracking for future style/layout invalidation.
//! - Explicit configurable limits for untrusted content.
//!
//! The shared [`layout::LayoutTree`] and the Visual/Reader projections in
//! [`projection`] and [`reader`] consume this same document and stylesheet.

pub mod arena;
pub mod css;
pub mod document;
pub mod js_bindings;
pub mod layout;
pub mod node;
pub mod parse;
pub mod projection;
pub mod reader;
pub mod text;

pub use css::{
    compute_style, compute_styles, parse_stylesheet, pseudo_content, ComputedStyle, CssRule,
    MediaCondition, Stylesheet,
};
pub use document::{Document, DomError, Limits};
pub use js_bindings::{install_dom_bindings, install_dom_bindings_with_css};
pub use layout::{layout_document, Edges, LayoutNode, LayoutTree};
pub use node::{
    Attribute, Attributes, DocumentTypeData, ElementData, NodeId, NodeKind, ShadowRootData,
    ShadowRootMode,
};
pub use parse::{parse_html, parse_html_with_limits, ParseError};
pub use projection::{project_visual, VisualCell, VisualProjection};
pub use reader::{extract_reader, ReaderArticle};
pub use text::{project_text, TextProjection};
