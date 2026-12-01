//! Node identities, node kinds, attributes, and the node record stored in the arena.

use std::fmt;

/// Stable identity of a node within one document.
///
/// The generation prevents a stale id from resolving after slot reuse; the
/// document field prevents ids from one document being used with another.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct NodeId {
    index: u32,
    generation: u32,
    document: u32,
}

impl NodeId {
    pub(crate) fn new(index: u32, generation: u32, document: u32) -> Self {
        Self {
            index,
            generation,
            document,
        }
    }

    pub fn index(self) -> u32 {
        self.index
    }

    pub fn generation(self) -> u32 {
        self.generation
    }

    pub fn document(self) -> u32 {
        self.document
    }
}

impl fmt::Debug for NodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "NodeId({}:{}@{})",
            self.document, self.index, self.generation
        )
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DocumentTypeData {
    pub name: String,
    pub public_id: String,
    pub system_id: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShadowRootMode {
    Open,
    Closed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShadowRootData {
    pub host: Option<NodeId>,
    pub mode: ShadowRootMode,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Attribute {
    pub name: String,
    pub value: String,
}

/// Ordered attribute list with bounded linear lookup.
///
/// Attribute counts are small in normal documents, so a small Vec avoids a
/// second allocation and preserves insertion order (important for serialization
/// and deterministic tests).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Attributes {
    entries: Vec<Attribute>,
    max_entries: usize,
    max_value_bytes: usize,
}

impl Attributes {
    pub fn new(max_entries: usize, max_value_bytes: usize) -> Self {
        Self {
            entries: Vec::new(),
            max_entries,
            max_value_bytes,
        }
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.entries
            .iter()
            .find(|attribute| attribute.name == name)
            .map(|attribute| attribute.value.as_str())
    }

    /// Insert or replace an attribute. Returns `false` if a limit is exceeded.
    pub fn set(&mut self, name: &str, value: &str) -> bool {
        if self.max_value_bytes > 0 && value.len() > self.max_value_bytes {
            return false;
        }
        if let Some(attribute) = self
            .entries
            .iter_mut()
            .find(|attribute| attribute.name == name)
        {
            attribute.value.clear();
            attribute.value.push_str(value);
            return true;
        }
        if self.max_entries > 0 && self.entries.len() >= self.max_entries {
            return false;
        }
        self.entries.push(Attribute {
            name: name.to_string(),
            value: value.to_string(),
        });
        true
    }

    pub fn remove(&mut self, name: &str) -> Option<String> {
        let index = self
            .entries
            .iter()
            .position(|attribute| attribute.name == name)?;
        Some(self.entries.remove(index).value)
    }

    pub fn contains(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &Attribute> {
        self.entries.iter()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn max_entries(&self) -> usize {
        self.max_entries
    }

    pub fn max_value_bytes(&self) -> usize {
        self.max_value_bytes
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ElementData {
    pub tag_name: String,
    pub namespace: String,
    pub attributes: Attributes,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NodeKind {
    Document,
    DocumentType(DocumentTypeData),
    Element(ElementData),
    Text(String),
    Comment(String),
    DocumentFragment,
    ShadowRoot(ShadowRootData),
}

impl NodeKind {
    pub fn is_element(&self) -> bool {
        matches!(self, Self::Element(_))
    }

    pub fn is_text(&self) -> bool {
        matches!(self, Self::Text(_))
    }

    pub fn is_comment(&self) -> bool {
        matches!(self, Self::Comment(_))
    }

    pub fn is_document(&self) -> bool {
        matches!(self, Self::Document)
    }

    pub fn is_document_type(&self) -> bool {
        matches!(self, Self::DocumentType(_))
    }

    pub fn is_fragment(&self) -> bool {
        matches!(self, Self::DocumentFragment)
    }

    pub fn is_shadow_root(&self) -> bool {
        matches!(self, Self::ShadowRoot(_))
    }

    /// Kinds that may contain children.
    pub fn can_have_children(&self) -> bool {
        matches!(
            self,
            Self::Document | Self::Element(_) | Self::DocumentFragment | Self::ShadowRoot(_)
        )
    }
}

pub struct Node {
    pub(crate) id: NodeId,
    pub(crate) kind: NodeKind,
    pub(crate) parent: Option<NodeId>,
    pub(crate) children: Vec<NodeId>,
}

impl Node {
    pub(crate) fn new(id: NodeId, kind: NodeKind) -> Self {
        Self {
            id,
            kind,
            parent: None,
            children: Vec::new(),
        }
    }

    pub fn id(&self) -> NodeId {
        self.id
    }

    pub fn kind(&self) -> &NodeKind {
        &self.kind
    }

    pub(crate) fn kind_mut(&mut self) -> &mut NodeKind {
        &mut self.kind
    }

    pub fn parent(&self) -> Option<NodeId> {
        self.parent
    }

    pub fn children(&self) -> &[NodeId] {
        &self.children
    }
}
