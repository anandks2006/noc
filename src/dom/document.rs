//! The Rust-owned document: arena storage, tree invariants, attributes, cloning,
//! text content, revision tracking, and bounded operations.

use std::fmt;

use super::arena::Arena;
use super::node::{
    Attributes, DocumentTypeData, ElementData, Node, NodeId, NodeKind, ShadowRootData,
    ShadowRootMode,
};

pub const HTML_NAMESPACE: &str = "http://www.w3.org/1999/xhtml";

pub const DOCUMENT_POSITION_DISCONNECTED: u16 = 1;
pub const DOCUMENT_POSITION_PRECEDING: u16 = 2;
pub const DOCUMENT_POSITION_FOLLOWING: u16 = 4;
pub const DOCUMENT_POSITION_CONTAINS: u16 = 8;
pub const DOCUMENT_POSITION_CONTAINED_BY: u16 = 16;
pub const DOCUMENT_POSITION_IMPLEMENTATION_SPECIFIC: u16 = 32;

/// Resource limits for an untrusted document. A zero value means "unlimited"
/// for that dimension, except `max_nodes`, where zero is treated as unlimited
/// to keep `Document::new()` usable in minimal tests.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub max_nodes: usize,
    pub max_depth: usize,
    pub max_children: usize,
    pub max_attributes: usize,
    pub max_attribute_bytes: usize,
    pub max_text_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_nodes: 1_000_000,
            max_depth: 512,
            max_children: 100_000,
            max_attributes: 1_024,
            max_attribute_bytes: 1024 * 1024,
            max_text_bytes: 8 * 1024 * 1024,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DomError {
    WrongDocument { expected: u32, actual: u32 },
    StaleNode(NodeId),
    NotFound,
    WrongParent,
    Cycle,
    InvalidNodeType(&'static str),
    InvalidName,
    Limit(&'static str),
}

impl fmt::Display for DomError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WrongDocument { expected, actual } => {
                write!(f, "node belongs to document {actual}, not {expected}")
            }
            Self::StaleNode(id) => write!(f, "stale node id {id:?}"),
            Self::NotFound => write!(f, "node not found"),
            Self::WrongParent => write!(f, "node is not a child of the given parent"),
            Self::Cycle => write!(f, "operation would create a cycle"),
            Self::InvalidNodeType(reason) => write!(f, "invalid node type: {reason}"),
            Self::InvalidName => write!(f, "invalid node name"),
            Self::Limit(name) => write!(f, "document limit exceeded: {name}"),
        }
    }
}

impl std::error::Error for DomError {}

type Result<T> = std::result::Result<T, DomError>;

/// A single authoritative document tree.
pub struct Document {
    id: u32,
    arena: Arena<Node>,
    root: NodeId,
    revision: u64,
    limits: Limits,
}

struct Snapshot {
    kind: NodeKind,
    children: Vec<Snapshot>,
}

impl Document {
    pub fn new() -> Result<Self> {
        Self::with_limits(Limits::default())
    }

    pub fn with_limits(limits: Limits) -> Result<Self> {
        let id = next_document_id();
        let mut document = Self {
            id,
            arena: Arena::new(),
            root: NodeId::new(0, 0, id),
            revision: 0,
            limits,
        };
        let root = document.alloc(NodeKind::Document)?;
        document.root = root;
        Ok(document)
    }

    pub fn document_id(&self) -> u32 {
        self.id
    }

    pub fn root(&self) -> NodeId {
        self.root
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn limits(&self) -> &Limits {
        &self.limits
    }

    pub fn node_count(&self) -> usize {
        self.arena.len()
    }

    pub fn node(&self, id: NodeId) -> Result<&Node> {
        if id.document() != self.id {
            return Err(DomError::WrongDocument {
                expected: self.id,
                actual: id.document(),
            });
        }
        self.arena
            .get(id.index(), id.generation())
            .ok_or(DomError::StaleNode(id))
    }

    fn node_mut(&mut self, id: NodeId) -> Result<&mut Node> {
        if id.document() != self.id {
            return Err(DomError::WrongDocument {
                expected: self.id,
                actual: id.document(),
            });
        }
        self.arena
            .get_mut(id.index(), id.generation())
            .ok_or(DomError::StaleNode(id))
    }

    fn alloc(&mut self, kind: NodeKind) -> Result<NodeId> {
        if self.limits.max_nodes > 0 && self.arena.len() >= self.limits.max_nodes {
            return Err(DomError::Limit("max_nodes"));
        }
        let document = self.id;
        let (index, generation) = self
            .arena
            .insert(Node::new(NodeId::new(0, 0, document), kind));
        let id = NodeId::new(index, generation, document);
        if let Some(node) = self.arena.get_mut(index, generation) {
            node.id = id;
        }
        self.revision = self.revision.wrapping_add(1);
        Ok(id)
    }

    fn bump(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    // ── Creation ────────────────────────────────────────────────────────────

    pub fn create_element(&mut self, tag_name: &str) -> Result<NodeId> {
        self.create_element_ns(HTML_NAMESPACE, tag_name)
    }

    pub fn create_element_ns(&mut self, namespace: &str, tag_name: &str) -> Result<NodeId> {
        let name = normalize_tag_name(namespace, tag_name);
        if name.is_empty() {
            return Err(DomError::InvalidName);
        }
        let attributes = Attributes::new(
            self.limits.max_attributes,
            self.limits.max_attribute_bytes,
        );
        self.alloc(NodeKind::Element(ElementData {
            tag_name: name,
            namespace: namespace.to_string(),
            attributes,
        }))
    }

    pub fn create_text(&mut self, data: &str) -> Result<NodeId> {
        if self.limits.max_text_bytes > 0 && data.len() > self.limits.max_text_bytes {
            return Err(DomError::Limit("max_text_bytes"));
        }
        self.alloc(NodeKind::Text(data.to_string()))
    }

    pub fn create_comment(&mut self, data: &str) -> Result<NodeId> {
        if self.limits.max_text_bytes > 0 && data.len() > self.limits.max_text_bytes {
            return Err(DomError::Limit("max_text_bytes"));
        }
        self.alloc(NodeKind::Comment(data.to_string()))
    }

    pub fn create_document_fragment(&mut self) -> Result<NodeId> {
        self.alloc(NodeKind::DocumentFragment)
    }

    pub fn create_document_type(
        &mut self,
        name: &str,
        public_id: &str,
        system_id: &str,
    ) -> Result<NodeId> {
        if name.is_empty() {
            return Err(DomError::InvalidName);
        }
        self.alloc(NodeKind::DocumentType(DocumentTypeData {
            name: name.to_string(),
            public_id: public_id.to_string(),
            system_id: system_id.to_string(),
        }))
    }

    pub fn create_shadow_root(
        &mut self,
        host: NodeId,
        mode: ShadowRootMode,
    ) -> Result<NodeId> {
        if !self.node(host)?.kind().is_element() {
            return Err(DomError::InvalidNodeType("shadow host must be an element"));
        }
        self.alloc(NodeKind::ShadowRoot(ShadowRootData {
            host: Some(host),
            mode,
        }))
    }

    // ── Traversal ───────────────────────────────────────────────────────────

    pub fn parent(&self, id: NodeId) -> Result<Option<NodeId>> {
        Ok(self.node(id)?.parent())
    }

    pub fn children(&self, id: NodeId) -> Result<&[NodeId]> {
        Ok(self.node(id)?.children())
    }

    pub fn first_child(&self, id: NodeId) -> Result<Option<NodeId>> {
        Ok(self.node(id)?.children().first().copied())
    }

    pub fn last_child(&self, id: NodeId) -> Result<Option<NodeId>> {
        Ok(self.node(id)?.children().last().copied())
    }

    pub fn next_sibling(&self, id: NodeId) -> Result<Option<NodeId>> {
        let node = self.node(id)?;
        let Some(parent) = node.parent() else {
            return Ok(None);
        };
        let siblings = self.node(parent)?.children();
        let index = siblings.iter().position(|child| *child == id);
        Ok(index.and_then(|index| siblings.get(index + 1).copied()))
    }

    pub fn previous_sibling(&self, id: NodeId) -> Result<Option<NodeId>> {
        let node = self.node(id)?;
        let Some(parent) = node.parent() else {
            return Ok(None);
        };
        let siblings = self.node(parent)?.children();
        let index = siblings.iter().position(|child| *child == id);
        Ok(index.and_then(|index| index.checked_sub(1)).and_then(|index| siblings.get(index).copied()))
    }

    pub fn contains(&self, ancestor: NodeId, node: NodeId) -> Result<bool> {
        self.node(ancestor)?;
        self.node(node)?;
        let mut current = Some(node);
        while let Some(id) = current {
            if id == ancestor {
                return Ok(true);
            }
            current = self.node(id)?.parent();
        }
        Ok(false)
    }

    pub fn depth(&self, id: NodeId) -> Result<usize> {
        let mut depth = 0usize;
        let mut current = id;
        loop {
            self.node(current)?;
            match self.node(current)?.parent() {
                Some(parent) => {
                    depth = depth.saturating_add(1);
                    if self.limits.max_depth > 0 && depth > self.limits.max_depth {
                        return Err(DomError::Limit("max_depth"));
                    }
                    current = parent;
                }
                None => return Ok(depth),
            }
        }
    }

    pub fn document_element(&self) -> Option<NodeId> {
        self.node(self.root)
            .ok()
            .and_then(|root| {
                root.children()
                    .iter()
                    .copied()
                    .find(|child| self.node(*child).map(|n| n.kind().is_element()).unwrap_or(false))
            })
    }

    // ── Tree mutation ───────────────────────────────────────────────────────

    pub fn append_child(&mut self, parent: NodeId, child: NodeId) -> Result<()> {
        let parent_kind = self.node(parent)?.kind().clone();
        let child_kind = self.node(child)?.kind().clone();
        if child == parent {
            return Err(DomError::Cycle);
        }
        if child == self.root {
            return Err(DomError::InvalidNodeType("document cannot be a child"));
        }
        if child_kind.is_fragment() {
            return self.append_fragment(parent, child);
        }
        if child_kind.is_document() || child_kind.is_shadow_root() {
            return Err(DomError::InvalidNodeType("node cannot be inserted as a child"));
        }
        if !parent_kind.can_have_children() {
            return Err(DomError::InvalidNodeType("parent cannot have children"));
        }
        self.validate_document_child(parent, &parent_kind, child, &child_kind)?;
        if self.contains(child, parent)? {
            return Err(DomError::Cycle);
        }
        let depth = self
            .depth(parent)?
            .saturating_add(1)
            .saturating_add(self.height(child)?);
        if self.limits.max_depth > 0 && depth > self.limits.max_depth {
            return Err(DomError::Limit("max_depth"));
        }
        if self.limits.max_children > 0
            && self.node(parent)?.children().len() >= self.limits.max_children
        {
            return Err(DomError::Limit("max_children"));
        }
        self.detach(child)?;
        self.node_mut(parent)?.children.push(child);
        self.node_mut(child)?.parent = Some(parent);
        self.bump();
        Ok(())
    }

    pub fn insert_before(
        &mut self,
        parent: NodeId,
        child: NodeId,
        reference: Option<NodeId>,
    ) -> Result<()> {
        let Some(reference) = reference else {
            return self.append_child(parent, child);
        };
        if reference == child {
            return Ok(());
        }
        let parent_kind = self.node(parent)?.kind().clone();
        let child_kind = self.node(child)?.kind().clone();
        if child == parent || child == self.root {
            return Err(DomError::Cycle);
        }
        if self.node(reference)?.parent() != Some(parent) {
            return Err(DomError::WrongParent);
        }
        if child_kind.is_fragment() {
            return self.insert_fragment_before(parent, child, reference);
        }
        if child_kind.is_document() || child_kind.is_shadow_root() {
            return Err(DomError::InvalidNodeType("node cannot be inserted as a child"));
        }
        if !parent_kind.can_have_children() {
            return Err(DomError::InvalidNodeType("parent cannot have children"));
        }
        self.validate_document_child(parent, &parent_kind, child, &child_kind)?;
        if self.contains(child, parent)? {
            return Err(DomError::Cycle);
        }
        let depth = self
            .depth(parent)?
            .saturating_add(1)
            .saturating_add(self.height(child)?);
        if self.limits.max_depth > 0 && depth > self.limits.max_depth {
            return Err(DomError::Limit("max_depth"));
        }
        self.detach(child)?;
        let siblings = &mut self.node_mut(parent)?.children;
        let index = siblings
            .iter()
            .position(|sibling| *sibling == reference)
            .ok_or(DomError::WrongParent)?;
        siblings.insert(index, child);
        self.node_mut(child)?.parent = Some(parent);
        self.bump();
        Ok(())
    }

    pub fn remove_child(&mut self, parent: NodeId, child: NodeId) -> Result<NodeId> {
        if self.node(child)?.parent() != Some(parent) {
            return Err(DomError::WrongParent);
        }
        self.detach(child)?;
        self.bump();
        Ok(child)
    }

    pub fn replace_child(
        &mut self,
        parent: NodeId,
        new_child: NodeId,
        old_child: NodeId,
    ) -> Result<NodeId> {
        if new_child == old_child {
            return Ok(old_child);
        }
        if self.node(old_child)?.parent() != Some(parent) {
            return Err(DomError::WrongParent);
        }
        self.insert_before(parent, new_child, Some(old_child))?;
        self.remove_child(parent, old_child)?;
        Ok(old_child)
    }

    pub fn append_fragment(&mut self, parent: NodeId, fragment: NodeId) -> Result<()> {
        if !self.node(fragment)?.kind().is_fragment() {
            return Err(DomError::InvalidNodeType("expected a DocumentFragment"));
        }
        let children = self.node(fragment)?.children().to_vec();
        for child in children {
            self.append_child(parent, child)?;
        }
        self.node_mut(fragment)?.children.clear();
        Ok(())
    }

    fn insert_fragment_before(
        &mut self,
        parent: NodeId,
        fragment: NodeId,
        reference: NodeId,
    ) -> Result<()> {
        if !self.node(fragment)?.kind().is_fragment() {
            return Err(DomError::InvalidNodeType("expected a DocumentFragment"));
        }
        let children = self.node(fragment)?.children().to_vec();
        for child in children {
            self.insert_before(parent, child, Some(reference))?;
        }
        self.node_mut(fragment)?.children.clear();
        Ok(())
    }

    fn detach(&mut self, child: NodeId) -> Result<()> {
        let parent = self.node(child)?.parent();
        if let Some(parent) = parent {
            let siblings = &mut self.node_mut(parent)?.children;
            siblings.retain(|sibling| *sibling != child);
            self.node_mut(child)?.parent = None;
        }
        Ok(())
    }

    fn validate_document_child(
        &self,
        parent: NodeId,
        parent_kind: &NodeKind,
        child: NodeId,
        child_kind: &NodeKind,
    ) -> Result<()> {
        if child_kind.is_document_type() && !parent_kind.is_document() {
            return Err(DomError::InvalidNodeType(
                "DocumentType is only valid under a Document",
            ));
        }
        if !parent_kind.is_document() {
            return Ok(());
        }
        if child_kind.is_text() {
            return Err(DomError::InvalidNodeType("Text is not valid under a Document"));
        }
        if child_kind.is_fragment() {
            return Err(DomError::InvalidNodeType(
                "DocumentFragment is not valid under a Document",
            ));
        }
        if child_kind.is_element() {
            for sibling in self.node(parent)?.children() {
                if *sibling != child
                    && self
                        .node(*sibling)
                        .map(|node| node.kind().is_element())
                        .unwrap_or(false)
                {
                    return Err(DomError::InvalidNodeType(
                        "Document already has a document element",
                    ));
                }
            }
        }
        if child_kind.is_document_type() {
            for sibling in self.node(parent)?.children() {
                if *sibling != child
                    && self
                        .node(*sibling)
                        .map(|node| node.kind().is_document_type())
                        .unwrap_or(false)
                {
                    return Err(DomError::InvalidNodeType(
                        "Document already has a doctype",
                    ));
                }
            }
        }
        Ok(())
    }

    fn height(&self, id: NodeId) -> Result<usize> {
        let mut stack = vec![(id, 0usize)];
        let mut max_height = 0usize;
        while let Some((current, depth)) = stack.pop() {
            if self.limits.max_depth > 0 && depth > self.limits.max_depth {
                return Err(DomError::Limit("max_depth"));
            }
            max_height = max_height.max(depth);
            for child in self.node(current)?.children() {
                stack.push((*child, depth.saturating_add(1)));
            }
        }
        Ok(max_height)
    }

    // ── Text content ────────────────────────────────────────────────────────

    pub fn text_content(&self, id: NodeId) -> Result<String> {
        if let NodeKind::Comment(data) = self.node(id)?.kind() {
            return Ok(data.clone());
        }
        let mut out = String::new();
        let mut stack = vec![id];
        while let Some(current) = stack.pop() {
            let node = self.node(current)?;
            match node.kind() {
                NodeKind::Text(data) => out.push_str(data),
                NodeKind::Comment(_) | NodeKind::DocumentType(_) => {}
                _ => {
                    for child in node.children().iter().rev() {
                        stack.push(*child);
                    }
                }
            }
        }
        Ok(out)
    }

    pub fn set_text_content(&mut self, id: NodeId, text: &str) -> Result<()> {
        if self.limits.max_text_bytes > 0 && text.len() > self.limits.max_text_bytes {
            return Err(DomError::Limit("max_text_bytes"));
        }
        let text_like = matches!(
            self.node(id)?.kind(),
            NodeKind::Text(_) | NodeKind::Comment(_)
        );
        let document_like = matches!(
            self.node(id)?.kind(),
            NodeKind::Document | NodeKind::DocumentType(_)
        );
        if text_like {
            let kind = self.node_mut(id)?.kind_mut();
            match kind {
                NodeKind::Text(data) | NodeKind::Comment(data) => {
                    data.clear();
                    data.push_str(text);
                }
                _ => unreachable!(),
            }
            self.bump();
        } else if document_like {
            return Err(DomError::InvalidNodeType(
                "textContent is not settable on this node",
            ));
        } else {
            let children = self.node(id)?.children().to_vec();
            for child in children {
                self.node_mut(child)?.parent = None;
            }
            self.node_mut(id)?.children.clear();
            if !text.is_empty() {
                let text_node = self.create_text(text)?;
                self.append_child(id, text_node)?;
            } else {
                self.bump();
            }
        }
        Ok(())
    }

    // ── Attributes ──────────────────────────────────────────────────────────

    pub fn get_attribute(&self, id: NodeId, name: &str) -> Result<Option<String>> {
        let name = self.normalized_attribute_name(id, name)?;
        match self.node(id)?.kind() {
            NodeKind::Element(element) => Ok(element.attributes.get(&name).map(str::to_string)),
            _ => Ok(None),
        }
    }

    pub fn has_attribute(&self, id: NodeId, name: &str) -> Result<bool> {
        Ok(self.get_attribute(id, name)?.is_some())
    }

    pub fn set_attribute(&mut self, id: NodeId, name: &str, value: &str) -> Result<()> {
        let normalized = self.normalized_attribute_name(id, name)?;
        let node = self.node_mut(id)?;
        let NodeKind::Element(element) = node.kind_mut() else {
            return Err(DomError::InvalidNodeType("attributes require an Element"));
        };
        if !element.attributes.set(&normalized, value) {
            return Err(DomError::Limit("attribute count or value size"));
        }
        self.bump();
        Ok(())
    }

    pub fn remove_attribute(&mut self, id: NodeId, name: &str) -> Result<Option<String>> {
        let normalized = self.normalized_attribute_name(id, name)?;
        let node = self.node_mut(id)?;
        let NodeKind::Element(element) = node.kind_mut() else {
            return Ok(None);
        };
        let removed = element.attributes.remove(&normalized);
        if removed.is_some() {
            self.bump();
        }
        Ok(removed)
    }

    pub fn attribute_names(&self, id: NodeId) -> Result<Vec<String>> {
        match self.node(id)?.kind() {
            NodeKind::Element(element) => Ok(element
                .attributes
                .iter()
                .map(|attribute| attribute.name.clone())
                .collect()),
            _ => Ok(Vec::new()),
        }
    }

    fn normalized_attribute_name(&self, id: NodeId, name: &str) -> Result<String> {
        let node = self.node(id)?;
        match node.kind() {
            NodeKind::Element(element) if element.namespace == HTML_NAMESPACE => {
                Ok(name.to_ascii_lowercase())
            }
            NodeKind::Element(_) => Ok(name.to_string()),
            _ => Err(DomError::InvalidNodeType("attributes require an Element")),
        }
    }

    // ── Selector queries (basic) ─────────────────────────────────────────────

    pub fn query_selector(&self, root: NodeId, selector: &str) -> Result<Option<NodeId>> {
        Ok(self.query_selector_all(root, selector)?.into_iter().next())
    }

    pub fn query_selector_all(&self, root: NodeId, selector: &str) -> Result<Vec<NodeId>> {
        self.node(root)?;
        let mut out = Vec::new();
        for part in split_top_level(selector, ',') {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            let steps = parse_selector(part)?;
            collect_selector_matches(self, root, &steps, &mut out);
        }
        // Preserve document order and deduplicate.
        let mut seen = std::collections::HashSet::new();
        out.retain(|id| seen.insert(*id));
        Ok(out)
    }

    pub fn clone_node(&mut self, id: NodeId, deep: bool) -> Result<NodeId> {
        let snapshot = self.snapshot(id, deep)?;
        self.materialize(snapshot)
    }

    /// Import a node from another document (deep or shallow) into this one.
    pub fn import_node(&mut self, source: &Document, id: NodeId, deep: bool) -> Result<NodeId> {
        let snapshot = source.snapshot(id, deep)?;
        self.materialize(snapshot)
    }

    fn snapshot(&self, id: NodeId, deep: bool) -> Result<Snapshot> {
        let node = self.node(id)?;
        let kind = match node.kind() {
            NodeKind::Document => {
                return Err(DomError::InvalidNodeType("cannot clone a Document"));
            }
            NodeKind::DocumentType(data) => NodeKind::DocumentType(data.clone()),
            NodeKind::Element(element) => NodeKind::Element(ElementData {
                tag_name: element.tag_name.clone(),
                namespace: element.namespace.clone(),
                attributes: element.attributes.clone(),
            }),
            NodeKind::Text(data) => NodeKind::Text(data.clone()),
            NodeKind::Comment(data) => NodeKind::Comment(data.clone()),
            NodeKind::DocumentFragment => NodeKind::DocumentFragment,
            NodeKind::ShadowRoot(shadow) => NodeKind::ShadowRoot(ShadowRootData {
                host: None,
                mode: shadow.mode,
            }),
        };
        let children = if deep {
            node.children()
                .iter()
                .map(|child| self.snapshot(*child, true))
                .collect::<Result<Vec<_>>>()?
        } else {
            Vec::new()
        };
        Ok(Snapshot { kind, children })
    }

    fn materialize(&mut self, snapshot: Snapshot) -> Result<NodeId> {
        let id = self.alloc(snapshot.kind)?;
        for child in snapshot.children {
            let child_id = self.materialize(child)?;
            self.append_child(id, child_id)?;
        }
        Ok(id)
    }

    // ── Document position ───────────────────────────────────────────────────

    pub fn compare_document_position(&self, a: NodeId, b: NodeId) -> Result<u16> {
        if a == b {
            return Ok(0);
        }
        if self.contains(a, b)? {
            return Ok(DOCUMENT_POSITION_FOLLOWING | DOCUMENT_POSITION_CONTAINED_BY);
        }
        if self.contains(b, a)? {
            return Ok(DOCUMENT_POSITION_PRECEDING | DOCUMENT_POSITION_CONTAINS);
        }
        let path_a = self.path_to_root(a)?;
        let path_b = self.path_to_root(b)?;
        if path_a.first() != path_b.first() {
            return Ok(DOCUMENT_POSITION_DISCONNECTED
                | DOCUMENT_POSITION_IMPLEMENTATION_SPECIFIC);
        }
        let mut index = 0usize;
        while index < path_a.len() && index < path_b.len() && path_a[index] == path_b[index] {
            index += 1;
        }
        if index == 0 || index >= path_a.len() || index >= path_b.len() {
            return Ok(DOCUMENT_POSITION_DISCONNECTED
                | DOCUMENT_POSITION_IMPLEMENTATION_SPECIFIC);
        }
        let parent = path_a[index - 1];
        let siblings = self.node(parent)?.children();
        let index_a = siblings.iter().position(|child| *child == path_a[index]);
        let index_b = siblings.iter().position(|child| *child == path_b[index]);
        match (index_a, index_b) {
            (Some(index_a), Some(index_b)) if index_b < index_a => {
                Ok(DOCUMENT_POSITION_PRECEDING)
            }
            _ => Ok(DOCUMENT_POSITION_FOLLOWING),
        }
    }

    fn path_to_root(&self, id: NodeId) -> Result<Vec<NodeId>> {
        let mut path = Vec::new();
        let mut current = Some(id);
        while let Some(node) = current {
            path.push(node);
            current = self.node(node)?.parent();
        }
        path.reverse();
        Ok(path)
    }

    pub fn shadow_root_host(&self, shadow_root: NodeId) -> Result<Option<NodeId>> {
        match self.node(shadow_root)?.kind() {
            NodeKind::ShadowRoot(shadow) => Ok(shadow.host),
            _ => Err(DomError::InvalidNodeType("not a ShadowRoot")),
        }
    }
}

// ── Selector helpers ────────────────────────────────────────────────────────

#[derive(Clone, Debug)]
enum Combinator {
    Descendant,
    Child,
    NextSibling,
    SubsequentSibling,
}

#[derive(Clone, Debug)]
struct SimpleSelector {
    universal: bool,
    tag: Option<String>,
    id: Option<String>,
    classes: Vec<String>,
    attributes: Vec<(String, Option<String>)>,
}

#[derive(Clone, Debug)]
struct CompoundSelector {
    simples: Vec<SimpleSelector>,
}

#[derive(Clone, Debug)]
struct SelectorStep {
    combinator: Combinator,
    compound: CompoundSelector,
}

fn split_top_level(text: &str, separator: char) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let chars: Vec<char> = text.chars().collect();
    for (i, ch) in chars.iter().enumerate() {
        match quote {
            Some(q) if *ch == q => quote = None,
            Some(_) => {}
            None if *ch == '"' || *ch == '\'' => quote = Some(*ch),
            None if *ch == '[' || *ch == '(' => depth += 1,
            None if (*ch == ']' || *ch == ')') && depth > 0 => depth -= 1,
            None if *ch == separator && depth == 0 => {
                out.push(&text[start..i]);
                start = i + ch.len_utf8();
            }
            _ => {}
        }
    }
    out.push(&text[start..]);
    out
}

fn parse_selector(selector: &str) -> Result<Vec<SelectorStep>> {
    let mut steps = Vec::new();
    let mut i = 0usize;
    let bytes = selector.as_bytes();
    let len = selector.len();
    // Skip leading whitespace.
    while i < len && selector[i..].starts_with(char::is_whitespace) {
        i += 1;
    }
    let (compound, next) = parse_compound(selector, i)?;
    steps.push(SelectorStep {
        combinator: Combinator::Descendant,
        compound,
    });
    i = next;
    loop {
        while i < len && selector[i..].starts_with(char::is_whitespace) {
            i += 1;
        }
        if i >= len {
            break;
        }
        let combinator = if bytes[i] == b'>' {
            i += 1;
            Combinator::Child
        } else if bytes[i] == b'+' {
            i += 1;
            Combinator::NextSibling
        } else if bytes[i] == b'~' {
            i += 1;
            Combinator::SubsequentSibling
        } else {
            Combinator::Descendant
        };
        while i < len && selector[i..].starts_with(char::is_whitespace) {
            i += 1;
        }
        if i >= len {
            break;
        }
        let (compound, next) = parse_compound(selector, i)?;
        steps.push(SelectorStep {
            combinator,
            compound,
        });
        i = next;
    }
    Ok(steps)
}

fn parse_compound(selector: &str, start: usize) -> Result<(CompoundSelector, usize)> {
    let mut simples = Vec::new();
    let mut i = start;
    let len = selector.len();
    while i < len {
        let ch = selector[i..].chars().next().unwrap();
        if ch.is_whitespace() || ch == '>' || ch == '+' || ch == '~' || ch == ',' {
            break;
        }
        if ch == '#' {
            i += 1;
            let (value, next) = parse_identifier(selector, i);
            if value.is_empty() {
                return Err(DomError::InvalidName);
            }
            simples.push(SimpleSelector {
                universal: false,
                tag: None,
                id: Some(value),
                classes: Vec::new(),
                attributes: Vec::new(),
            });
            i = next;
        } else if ch == '.' {
            i += 1;
            let (value, next) = parse_identifier(selector, i);
            if value.is_empty() {
                return Err(DomError::InvalidName);
            }
            // Append to the last simple selector if possible, otherwise create universal.
            if let Some(last) = simples.last_mut() {
                last.classes.push(value);
            } else {
                simples.push(SimpleSelector {
                    universal: false,
                    tag: None,
                    id: None,
                    classes: vec![value],
                    attributes: Vec::new(),
                });
            }
            i = next;
        } else if ch == '[' {
            let close = selector[i..].find(']').map(|n| i + n).ok_or(DomError::InvalidName)?;
            let content = selector[i + 1..close].trim();
            let (name, value) = if let Some(eq) = content.find('=') {
                (
                    content[..eq].trim().to_string(),
                    Some(content[eq + 1..].trim().trim_matches('"').trim_matches('\'').to_string()),
                )
            } else {
                (content.to_string(), None)
            };
            if let Some(last) = simples.last_mut() {
                last.attributes.push((name, value));
            } else {
                simples.push(SimpleSelector {
                    universal: false,
                    tag: None,
                    id: None,
                    classes: Vec::new(),
                    attributes: vec![(name, value)],
                });
            }
            i = close + 1;
        } else if ch == '*' {
            i += 1;
            simples.push(SimpleSelector {
                universal: true,
                tag: None,
                id: None,
                classes: Vec::new(),
                attributes: Vec::new(),
            });
        } else if ch == ':' {
            // Minimal pseudo-class support.
            let (pseudo, next) = parse_pseudo(selector, i)?;
            if let Some(last) = simples.last_mut() {
                last.attributes.push((pseudo, None));
            } else {
                simples.push(SimpleSelector {
                    universal: true,
                    tag: None,
                    id: None,
                    classes: Vec::new(),
                    attributes: vec![(pseudo, None)],
                });
            }
            i = next;
        } else {
            let (value, next) = parse_identifier(selector, i);
            if value.is_empty() {
                return Err(DomError::InvalidName);
            }
            if let Some(last) = simples.last_mut() {
                if last.tag.is_none() && !last.universal && last.id.is_none() && last.classes.is_empty() && last.attributes.is_empty() {
                    last.tag = Some(value);
                } else {
                    simples.push(SimpleSelector {
                        universal: false,
                        tag: Some(value),
                        id: None,
                        classes: Vec::new(),
                        attributes: Vec::new(),
                    });
                }
            } else {
                simples.push(SimpleSelector {
                    universal: false,
                    tag: Some(value),
                    id: None,
                    classes: Vec::new(),
                    attributes: Vec::new(),
                });
            }
            i = next;
        }
    }
    if simples.is_empty() {
        return Err(DomError::InvalidName);
    }
    Ok((CompoundSelector { simples }, i))
}

fn parse_identifier(text: &str, start: usize) -> (String, usize) {
    let mut end = start;
    while end < text.len() {
        let ch = text[end..].chars().next().unwrap();
        if ch.is_alphanumeric() || ch == '-' || ch == '_' {
            end += ch.len_utf8();
        } else {
            break;
        }
    }
    (text[start..end].to_string(), end)
}

fn parse_pseudo(text: &str, start: usize) -> Result<(String, usize)> {
    // Return a pseudo marker stored as an attribute-like tuple.
    let mut i = start;
    if !text[i..].starts_with(':') {
        return Err(DomError::InvalidName);
    }
    i += 1;
    let (name, next) = parse_identifier(text, i);
    i = next;
    let pseudo = format!(":{}", name);
    if i < text.len() && text.as_bytes()[i] == b'(' {
        // Skip a balanced parenthesized argument.
        let mut depth = 0i32;
        while i < text.len() {
            let ch = text[i..].chars().next().unwrap();
            if ch == '(' {
                depth += 1;
            } else if ch == ')' {
                depth -= 1;
                i += ch.len_utf8();
                if depth == 0 {
                    break;
                }
                continue;
            }
            i += ch.len_utf8();
        }
    }
    Ok((pseudo, i))
}

fn collect_selector_matches(
    document: &Document,
    root: NodeId,
    steps: &[SelectorStep],
    out: &mut Vec<NodeId>,
) {
    if steps.is_empty() {
        return;
    }
    let mut current: Vec<NodeId> = all_descendants(document, root);
    // First step is descendant-relative to root.
    current.retain(|node| matches_compound(document, *node, &steps[0].compound));
    for step in steps.iter().skip(1) {
        let mut next = Vec::new();
        for node in &current {
            let relatives: Vec<NodeId> = match step.combinator {
                Combinator::Descendant => all_descendants(document, *node),
                Combinator::Child => document.children(*node).unwrap_or(&[]).to_vec(),
                Combinator::NextSibling => document.next_sibling(*node).unwrap_or(None).into_iter().collect(),
                Combinator::SubsequentSibling => following_siblings(document, *node),
            };
            for relative in relatives {
                if matches_compound(document, relative, &step.compound)
                    && !next.contains(&relative)
                {
                    next.push(relative);
                }
            }
        }
        current = next;
    }
    for node in current {
        if !out.contains(&node) {
            out.push(node);
        }
    }
}

fn all_descendants(document: &Document, root: NodeId) -> Vec<NodeId> {
    let mut out = Vec::new();
    let mut stack: Vec<NodeId> = document
        .children(root)
        .unwrap_or(&[])
        .iter()
        .rev()
        .copied()
        .collect();
    while let Some(node) = stack.pop() {
        out.push(node);
        if let Ok(children) = document.children(node) {
            for child in children.iter().rev() {
                stack.push(*child);
            }
        }
    }
    out
}

fn following_siblings(document: &Document, node: NodeId) -> Vec<NodeId> {
    let mut out = Vec::new();
    let mut current = node;
    while let Ok(Some(next)) = document.next_sibling(current) {
        out.push(next);
        current = next;
    }
    out
}

fn matches_compound(document: &Document, node: NodeId, compound: &CompoundSelector) -> bool {
    let Ok(node) = document.node(node) else {
        return false;
    };
    let NodeKind::Element(element) = node.kind() else {
        return false;
    };
    compound.simples.iter().all(|simple| matches_simple(document, node, element, simple))
}

fn matches_simple(
    document: &Document,
    node: &Node,
    element: &ElementData,
    simple: &SimpleSelector,
) -> bool {
    if let Some(tag) = &simple.tag {
        if element.tag_name != *tag {
            return false;
        }
    }
    if let Some(id) = &simple.id {
        if element.attributes.get("id") != Some(id.as_str()) {
            return false;
        }
    }
    for class in &simple.classes {
        let class_attr = element.attributes.get("class").unwrap_or("");
        if !class_attr.split_whitespace().any(|token| token == class) {
            return false;
        }
    }
    for (name, value) in &simple.attributes {
        if name.starts_with(':') {
            // Minimal pseudo-class handling.
            match name.as_str() {
                ":first-child" => {
                    if document
                        .previous_sibling(node.id())
                        .unwrap_or(None)
                        .is_some()
                    {
                        return false;
                    }
                }
                ":last-child" => {
                    if document.next_sibling(node.id()).unwrap_or(None).is_some() {
                        return false;
                    }
                }
                ":not" => {}
                _ => {}
            }
            continue;
        }
        if !element.attributes.contains(name) {
            return false;
        }
        if let Some(expected) = value {
            if element.attributes.get(name) != Some(expected.as_str()) {
                return false;
            }
        }
    }
    true
}

fn normalize_tag_name(namespace: &str, tag_name: &str) -> String {
    if namespace == HTML_NAMESPACE {
        tag_name.to_ascii_lowercase()
    } else {
        tag_name.to_string()
    }
}

fn next_document_id() -> u32 {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document() -> Document {
        Document::new().expect("document")
    }

    #[test]
    fn create_append_and_traverse() {
        let mut doc = document();
        let html = doc.create_element("html").expect("html");
        let body = doc.create_element("body").expect("body");
        let div = doc.create_element("div").expect("div");
        let text = doc.create_text("hello").expect("text");
        doc.append_child(doc.root(), html).expect("append html");
        doc.append_child(html, body).expect("append body");
        doc.append_child(body, div).expect("append div");
        doc.append_child(div, text).expect("append text");

        assert_eq!(doc.document_element(), Some(html));
        assert_eq!(doc.parent(div).unwrap(), Some(body));
        assert_eq!(doc.first_child(body).unwrap(), Some(div));
        assert_eq!(doc.last_child(body).unwrap(), Some(div));
        assert_eq!(doc.next_sibling(div).unwrap(), None);
        assert_eq!(doc.previous_sibling(div).unwrap(), None);
        assert_eq!(doc.text_content(div).unwrap(), "hello");
        assert!(doc.contains(html, text).unwrap());
        assert!(!doc.contains(text, html).unwrap());
    }

    #[test]
    fn moving_a_node_detaches_it_from_the_old_parent() {
        let mut doc = document();
        let body = doc.create_element("body").expect("body");
        let a = doc.create_element("div").expect("a");
        let b = doc.create_element("section").expect("b");
        doc.append_child(body, a).expect("a");
        doc.append_child(body, b).expect("b");
        doc.append_child(a, b).expect("move b");
        assert_eq!(doc.parent(b).unwrap(), Some(a));
        assert_eq!(doc.children(body).unwrap(), &[a]);
        assert_eq!(doc.children(a).unwrap(), &[b]);
    }

    #[test]
    fn removing_a_node_detaches_it_but_keeps_it_alive() {
        let mut doc = document();
        let body = doc.create_element("body").expect("body");
        let div = doc.create_element("div").expect("div");
        doc.append_child(body, div).expect("append");
        doc.remove_child(body, div).expect("remove");
        assert_eq!(doc.parent(div).unwrap(), None);
        assert!(doc.node(div).is_ok(), "detached nodes remain valid");
        assert!(doc.children(body).unwrap().is_empty());
    }

    #[test]
    fn append_rejects_cycles_and_self_insertion() {
        let mut doc = document();
        let body = doc.create_element("body").expect("body");
        let div = doc.create_element("div").expect("div");
        doc.append_child(body, div).expect("append");
        assert_eq!(doc.append_child(div, body), Err(DomError::Cycle));
        assert_eq!(doc.append_child(div, div), Err(DomError::Cycle));
    }

    #[test]
    fn fragment_insertion_moves_children_and_empties_fragment() {
        let mut doc = document();
        let body = doc.create_element("body").expect("body");
        let fragment = doc.create_document_fragment().expect("fragment");
        let one = doc.create_element("div").expect("one");
        let two = doc.create_element("span").expect("two");
        doc.append_child(fragment, one).expect("one");
        doc.append_child(fragment, two).expect("two");
        doc.append_child(body, fragment).expect("insert fragment");
        assert_eq!(doc.children(body).unwrap(), &[one, two]);
        assert!(doc.children(fragment).unwrap().is_empty());
        assert_eq!(doc.parent(one).unwrap(), Some(body));
    }

    #[test]
    fn clone_is_detached_and_deep_or_shallow_as_requested() {
        let mut doc = document();
        let body = doc.create_element("body").expect("body");
        let div = doc.create_element("div").expect("div");
        doc.set_attribute(div, "id", "source").expect("attr");
        let text = doc.create_text("content").expect("text");
        doc.append_child(body, div).expect("div");
        doc.append_child(div, text).expect("text");

        let shallow = doc.clone_node(div, false).expect("shallow");
        assert_eq!(doc.parent(shallow).unwrap(), None);
        assert!(doc.children(shallow).unwrap().is_empty());
        assert_eq!(
            doc.get_attribute(shallow, "id").unwrap().as_deref(),
            Some("source")
        );

        let deep = doc.clone_node(div, true).expect("deep");
        assert_eq!(doc.text_content(deep).unwrap(), "content");
        assert_eq!(doc.parent(deep).unwrap(), None);
    }

    #[test]
    fn import_rejects_cross_document_ids_and_imports_a_clone() {
        let mut first = document();
        let mut second = document();
        let div = first.create_element("div").expect("div");
        first.set_attribute(div, "data-x", "1").expect("attr");
        assert!(matches!(
            second.node(div),
            Err(DomError::WrongDocument { .. })
        ));
        let imported = second.import_node(&first, div, true).expect("import");
        assert_eq!(second.text_content(imported).unwrap(), "");
        assert_eq!(
            second.get_attribute(imported, "data-x").unwrap().as_deref(),
            Some("1")
        );
    }

    #[test]
    fn text_content_set_replaces_children_with_one_text_node() {
        let mut doc = document();
        let body = doc.create_element("body").expect("body");
        let div = doc.create_element("div").expect("div");
        let old = doc.create_text("old").expect("text");
        doc.append_child(body, div).expect("div");
        doc.append_child(div, old).expect("old");
        doc.set_text_content(div, "new").expect("set text");
        assert_eq!(doc.text_content(div).unwrap(), "new");
        assert_eq!(doc.children(div).unwrap().len(), 1);
        doc.set_text_content(div, "").expect("clear");
        assert!(doc.children(div).unwrap().is_empty());
    }

    #[test]
    fn attributes_are_normalized_and_bounded() {
        let mut doc = document();
        let div = doc.create_element("div").expect("div");
        doc.set_attribute(div, "ID", "x").expect("attr");
        assert_eq!(doc.get_attribute(div, "id").unwrap().as_deref(), Some("x"));
        assert!(doc.has_attribute(div, "ID").unwrap());
        assert_eq!(doc.attribute_names(div).unwrap(), vec!["id"]);
        doc.remove_attribute(div, "Id").expect("remove");
        assert!(!doc.has_attribute(div, "id").unwrap());

        let mut limited = Document::with_limits(Limits {
            max_attributes: 1,
            max_attribute_bytes: 4,
            ..Limits::default()
        })
        .expect("limited");
        let el = limited.create_element("div").expect("el");
        limited.set_attribute(el, "a", "1234").expect("first");
        assert_eq!(
            limited.set_attribute(el, "b", "1"),
            Err(DomError::Limit("attribute count or value size"))
        );
        assert_eq!(
            limited.set_attribute(el, "a", "12345"),
            Err(DomError::Limit("attribute count or value size"))
        );
    }

    #[test]
    fn document_accepts_one_document_element_and_no_text() {
        let mut doc = document();
        let html = doc.create_element("html").expect("html");
        doc.append_child(doc.root(), html).expect("html");
        let second = doc.create_element("html").expect("second");
        assert!(matches!(
            doc.append_child(doc.root(), second),
            Err(DomError::InvalidNodeType(_))
        ));
        let text = doc.create_text("bad").expect("text");
        assert!(matches!(
            doc.append_child(doc.root(), text),
            Err(DomError::InvalidNodeType(_))
        ));
    }

    #[test]
    fn limits_reject_excess_nodes_depth_and_text() {
        let mut doc = Document::with_limits(Limits {
            max_nodes: 3,
            max_depth: 1,
            max_text_bytes: 2,
            ..Limits::default()
        })
        .expect("document");
        let body = doc.create_element("body").expect("body");
        assert_eq!(doc.create_text("long"), Err(DomError::Limit("max_text_bytes")));
        let child = doc.create_element("div").expect("child");
        doc.append_child(doc.root(), body).expect("body");
        assert_eq!(
            doc.append_child(body, child),
            Err(DomError::Limit("max_depth"))
        );
        // The arena already contains the Document + body + child.
        assert_eq!(doc.create_element("span"), Err(DomError::Limit("max_nodes")));
    }

    #[test]
    fn revision_changes_on_mutation() {
        let mut doc = document();
        let body = doc.create_element("body").expect("body");
        let before = doc.revision();
        doc.append_child(doc.root(), body).expect("append");
        let after_append = doc.revision();
        assert!(after_append > before);
        doc.set_attribute(body, "id", "main").expect("attr");
        assert!(doc.revision() > after_append);
    }

    #[test]
    fn compare_document_position_handles_tree_order() {
        let mut doc = document();
        let body = doc.create_element("body").expect("body");
        let a = doc.create_element("div").expect("a");
        let b = doc.create_element("div").expect("b");
        doc.append_child(body, a).expect("a");
        doc.append_child(body, b).expect("b");
        assert_eq!(doc.compare_document_position(a, b).unwrap(), DOCUMENT_POSITION_FOLLOWING);
        assert_eq!(doc.compare_document_position(b, a).unwrap(), DOCUMENT_POSITION_PRECEDING);
        assert_eq!(
            doc.compare_document_position(body, a).unwrap(),
            DOCUMENT_POSITION_FOLLOWING | DOCUMENT_POSITION_CONTAINED_BY
        );
        let detached = doc.create_element("section").expect("detached");
        assert_eq!(
            doc.compare_document_position(a, detached).unwrap(),
            DOCUMENT_POSITION_DISCONNECTED | DOCUMENT_POSITION_IMPLEMENTATION_SPECIFIC
        );
    }

    #[test]
    fn shadow_root_records_its_host_and_mode() {
        let mut doc = document();
        let host = doc.create_element("div").expect("host");
        let root = doc
            .create_shadow_root(host, ShadowRootMode::Open)
            .expect("shadow");
        assert_eq!(doc.shadow_root_host(root).unwrap(), Some(host));
        match doc.node(root).unwrap().kind() {
            NodeKind::ShadowRoot(shadow) => assert_eq!(shadow.mode, ShadowRootMode::Open),
            _ => panic!("expected shadow root"),
        }
    }
}
