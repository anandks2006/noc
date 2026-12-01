//! html5ever -> Rust DOM conversion.
//!
//! This is Phase 2 of the shared DOM rewrite: parsing still uses html5ever's
//! tree sink, then converts once into the authoritative Rust [`Document`].
//! The live engine continues to use its JavaScript DOM until the bindings
//! migration lands.

use html5ever::driver::parse_document;
use html5ever::tendril::TendrilSink;
use markup5ever_rcdom::{Handle, NodeData, RcDom};

use super::document::{DomError, Document, Limits};
use super::node::NodeId;

#[derive(Debug)]
pub enum ParseError {
    Io(String),
    Dom(DomError),
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(message) => write!(f, "HTML parse I/O error: {message}"),
            Self::Dom(error) => write!(f, "DOM construction error: {error}"),
        }
    }
}

impl std::error::Error for ParseError {}

impl From<DomError> for ParseError {
    fn from(error: DomError) -> Self {
        Self::Dom(error)
    }
}

pub fn parse_html(html: &str) -> Result<Document, ParseError> {
    parse_html_with_limits(html, Limits::default())
}

pub fn parse_html_with_limits(html: &str, limits: Limits) -> Result<Document, ParseError> {
    let parsed = parse_document(RcDom::default(), Default::default())
        .from_utf8()
        .read_from(&mut html.as_bytes())
        .map_err(|error| ParseError::Io(error.to_string()))?;
    let mut document = Document::with_limits(limits)?;

    match &parsed.document.data {
        NodeData::Document => {
            for child in parsed.document.children.borrow().iter() {
                let id = convert_node(child, &mut document)?;
                document.append_child(document.root(), id)?;
            }
        }
        _ => {
            let id = convert_node(&parsed.document, &mut document)?;
            document.append_child(document.root(), id)?;
        }
    }

    Ok(document)
}

fn convert_node(handle: &Handle, document: &mut Document) -> Result<NodeId, ParseError> {
    match &handle.data {
        NodeData::Document => {
            // Nested Document nodes do not occur, but convert their children
            // rather than dropping content if a future sink produces one.
            let mut first = None;
            for child in handle.children.borrow().iter() {
                let id = convert_node(child, document)?;
                document.append_child(document.root(), id)?;
                if first.is_none() {
                    first = Some(id);
                }
            }
            Ok(first.unwrap_or(document.root()))
        }
        NodeData::Doctype {
            name,
            public_id,
            system_id,
        } => Ok(document.create_document_type(name, public_id, system_id)?),
        NodeData::Text { contents } => {
            Ok(document.create_text(&contents.borrow().to_string())?)
        }
        NodeData::Comment { contents } => {
            Ok(document.create_comment(contents)?)
        }
        NodeData::ProcessingInstruction { target, contents } => {
            Ok(document.create_comment(&format!("?{} {}", target, contents))?)
        }
        NodeData::Element {
            name,
            attrs,
            template_contents,
            ..
        } => {
            let namespace = name.ns.to_string();
            let id = document.create_element_ns(&namespace, &name.local)?;
            for attribute in attrs.borrow().iter() {
                document.set_attribute(id, &attribute.name.local, &attribute.value)?;
            }
            for child in handle.children.borrow().iter() {
                let child_id = convert_node(child, document)?;
                document.append_child(id, child_id)?;
            }
            if let Some(template) = template_contents.borrow().as_ref() {
                for child in template.children.borrow().iter() {
                    let child_id = convert_node(child, document)?;
                    document.append_child(id, child_id)?;
                }
            }
            Ok(id)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{parse_html, parse_html_with_limits};
    use crate::dom::document::HTML_NAMESPACE;
    use crate::dom::node::NodeKind;
    use crate::dom::{Document, Limits};

    fn elements(document: &Document) -> Vec<(crate::dom::NodeId, String)> {
        let mut out = Vec::new();
        let mut stack = vec![document.root()];
        while let Some(id) = stack.pop() {
            if let Ok(node) = document.node(id) {
                if let NodeKind::Element(element) = node.kind() {
                    out.push((id, element.tag_name.clone()));
                }
                for child in node.children().iter().rev() {
                    stack.push(*child);
                }
            }
        }
        out
    }

    #[test]
    fn parses_structure_text_attributes_and_comment() {
        let doc = parse_html(
            "<!doctype html><html><body><div id=\"x\" data-y=\"z\">Hi <!--note--></div></body></html>",
        )
        .expect("parse");
        let elements = elements(&doc);
        assert!(elements.iter().any(|(_, tag)| tag == "html"));
        assert!(elements.iter().any(|(_, tag)| tag == "body"));
        let div = elements
            .iter()
            .find(|(_, tag)| tag == "div")
            .map(|(id, _)| *id)
            .expect("div");
        assert_eq!(
            doc.get_attribute(div, "id").unwrap().as_deref(),
            Some("x")
        );
        assert_eq!(
            doc.get_attribute(div, "DATA-Y").unwrap().as_deref(),
            Some("z")
        );
        assert_eq!(doc.text_content(div).unwrap(), "Hi ");
        let html = doc.document_element().expect("document element");
        match doc.node(html).unwrap().kind() {
            NodeKind::Element(element) => assert_eq!(element.namespace, HTML_NAMESPACE),
            _ => panic!("expected element"),
        }
    }

    #[test]
    fn recovers_malformed_html_with_html5ever_rules() {
        let doc = parse_html("<p>one<p>two<div>three").expect("parse");
        let paragraphs = elements(&doc)
            .into_iter()
            .filter(|(_, tag)| tag == "p")
            .count();
        assert_eq!(paragraphs, 2);
        assert!(doc.text_content(doc.root()).unwrap().contains("three"));
    }

    #[test]
    fn applies_document_limits_during_conversion() {
        let result = parse_html_with_limits(
            "<div><span><b>x</b></span></div>",
            Limits {
                max_depth: 1,
                ..Limits::default()
            },
        );
        assert!(result.is_err(), "depth limit should reject the tree");
    }
}
