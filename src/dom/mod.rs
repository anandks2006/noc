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
//! Visual/reader modes and the shared layout tree are not part of this module.

pub mod arena;
pub mod css;
pub mod document;
pub mod js_bindings;
pub mod layout;
pub mod node;
pub mod parse;

pub use css::{ComputedStyle, CssRule, MediaCondition, Stylesheet, compute_style, compute_styles, parse_stylesheet};
pub use document::{DomError, Document, Limits};
pub use js_bindings::{install_dom_bindings, install_dom_bindings_with_css};
pub use layout::{Edges, LayoutNode, LayoutTree, layout_document};
pub use node::{
    Attribute, Attributes, DocumentTypeData, ElementData, NodeId, NodeKind, ShadowRootData,
    ShadowRootMode,
};
pub use parse::{parse_html, parse_html_with_limits, ParseError};
