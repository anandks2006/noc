//! The Rust-owned document: arena storage, tree invariants, attributes, cloning,
//! text content, revision tracking, and bounded operations.

use std::collections::HashMap;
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
    /// Live form-control properties (DOM `value`/`checked` are properties, not
    /// attributes). Projections read these so Visual mode reflects edits made
    /// through app JavaScript or interactive commands.
    live_values: HashMap<NodeId, String>,
    live_checked: HashMap<NodeId, bool>,
    /// Stable interactive control indices owned by the shared document. JS
    /// commands use the same indices; Rust text/visual projections read them
    /// without re-formatting the page in JavaScript.
    interactive_indices: HashMap<NodeId, usize>,
    interactive_labels: HashMap<NodeId, String>,
    interactive_kinds: HashMap<NodeId, String>,
    next_interactive_index: usize,
    /// Shadow host -> shadow root mapping. Shadow roots are not regular
    /// children of their host, so this keeps shadow traversal explicit.
    shadow_roots: HashMap<NodeId, NodeId>,
    /// Constructable/adopted stylesheet text keyed by document root or shadow
    /// root. Scoped to that tree during style computation.
    adopted_styles: HashMap<NodeId, String>,
    /// Interactive UI state used by CSS `:focus`/`:hover` pseudo-classes.
    focus_node: Option<NodeId>,
    hover_node: Option<NodeId>,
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
            live_values: HashMap::new(),
            live_checked: HashMap::new(),
            interactive_indices: HashMap::new(),
            interactive_labels: HashMap::new(),
            interactive_kinds: HashMap::new(),
            next_interactive_index: 0,
            shadow_roots: HashMap::new(),
            adopted_styles: HashMap::new(),
            focus_node: None,
            hover_node: None,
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

    /// Record a live form-control value property without mutating the `value`
    /// attribute, matching DOM property semantics while keeping the projection
    /// engine able to see edits.
    pub fn set_live_value(&mut self, id: NodeId, value: String) -> Result<()> {
        self.node(id)?;
        let changed = self.live_values.get(&id) != Some(&value);
        self.live_values.insert(id, value);
        if changed {
            self.revision = self.revision.wrapping_add(1);
        }
        Ok(())
    }

    pub fn live_value(&self, id: NodeId) -> Option<&str> {
        self.live_values.get(&id).map(String::as_str)
    }

    pub fn set_live_checked(&mut self, id: NodeId, checked: bool) -> Result<()> {
        self.node(id)?;
        let changed = self.live_checked.get(&id).copied() != Some(checked);
        self.live_checked.insert(id, checked);
        if changed {
            self.revision = self.revision.wrapping_add(1);
        }
        Ok(())
    }

    pub fn live_checked(&self, id: NodeId) -> Option<bool> {
        self.live_checked.get(&id).copied()
    }

    /// Register or refresh an interactive control, assigning a stable 1-based
    /// index for the lifetime of this document.
    pub fn register_interactive(&mut self, id: NodeId, kind: &str, label: &str) -> Result<usize> {
        self.node(id)?;
        let index = if let Some(&index) = self.interactive_indices.get(&id) {
            index
        } else {
            self.next_interactive_index += 1;
            let index = self.next_interactive_index;
            self.interactive_indices.insert(id, index);
            index
        };
        self.interactive_labels.insert(id, label.to_string());
        self.interactive_kinds.insert(id, kind.to_string());
        Ok(index)
    }

    pub fn interactive_index(&self, id: NodeId) -> Option<usize> {
        self.interactive_indices.get(&id).copied()
    }

    pub fn interactive_label(&self, id: NodeId) -> Option<&str> {
        self.interactive_labels.get(&id).map(String::as_str)
    }

    pub fn interactive_kind(&self, id: NodeId) -> Option<&str> {
        self.interactive_kinds.get(&id).map(String::as_str)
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
        let attributes =
            Attributes::new(self.limits.max_attributes, self.limits.max_attribute_bytes);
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

    pub fn create_shadow_root(&mut self, host: NodeId, mode: ShadowRootMode) -> Result<NodeId> {
        if !self.node(host)?.kind().is_element() {
            return Err(DomError::InvalidNodeType("shadow host must be an element"));
        }
        let root = self.alloc(NodeKind::ShadowRoot(ShadowRootData {
            host: Some(host),
            mode,
        }))?;
        self.shadow_roots.insert(host, root);
        Ok(root)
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
        Ok(index
            .and_then(|index| index.checked_sub(1))
            .and_then(|index| siblings.get(index).copied()))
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
        self.node(self.root).ok().and_then(|root| {
            root.children().iter().copied().find(|child| {
                self.node(*child)
                    .map(|n| n.kind().is_element())
                    .unwrap_or(false)
            })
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
            return Err(DomError::InvalidNodeType(
                "node cannot be inserted as a child",
            ));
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
            return Err(DomError::InvalidNodeType(
                "node cannot be inserted as a child",
            ));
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
            return Err(DomError::InvalidNodeType(
                "Text is not valid under a Document",
            ));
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
                    return Err(DomError::InvalidNodeType("Document already has a doctype"));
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

    /// Test one node against a selector list without scanning the whole tree.
    pub fn matches_selector(&self, node: NodeId, selector: &str) -> Result<bool> {
        self.node(node)?;
        Ok(selector_list_matches_node(self, node, selector))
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
            return Ok(DOCUMENT_POSITION_DISCONNECTED | DOCUMENT_POSITION_IMPLEMENTATION_SPECIFIC);
        }
        let mut index = 0usize;
        while index < path_a.len() && index < path_b.len() && path_a[index] == path_b[index] {
            index += 1;
        }
        if index == 0 || index >= path_a.len() || index >= path_b.len() {
            return Ok(DOCUMENT_POSITION_DISCONNECTED | DOCUMENT_POSITION_IMPLEMENTATION_SPECIFIC);
        }
        let parent = path_a[index - 1];
        let siblings = self.node(parent)?.children();
        let index_a = siblings.iter().position(|child| *child == path_a[index]);
        let index_b = siblings.iter().position(|child| *child == path_b[index]);
        match (index_a, index_b) {
            (Some(index_a), Some(index_b)) if index_b < index_a => Ok(DOCUMENT_POSITION_PRECEDING),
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

    pub fn shadow_root_for_host(&self, host: NodeId) -> Option<NodeId> {
        self.shadow_roots.get(&host).copied()
    }

    /// Set the concatenated constructable/adopted stylesheet CSS for a tree
    /// root (document root or shadow root).
    pub fn set_adopted_styles(&mut self, root: NodeId, css: String) -> Result<()> {
        self.node(root)?;
        let changed = self.adopted_styles.get(&root) != Some(&css);
        if css.is_empty() {
            self.adopted_styles.remove(&root);
        } else {
            self.adopted_styles.insert(root, css);
        }
        if changed {
            self.revision = self.revision.wrapping_add(1);
        }
        Ok(())
    }

    pub fn adopted_styles(&self, root: NodeId) -> Option<&str> {
        self.adopted_styles.get(&root).map(String::as_str)
    }

    pub fn set_focus_node(&mut self, node: Option<NodeId>) -> Result<()> {
        if let Some(id) = node {
            self.node(id)?;
        }
        if self.focus_node != node {
            self.focus_node = node;
            self.revision = self.revision.wrapping_add(1);
        }
        Ok(())
    }

    pub fn focus_node(&self) -> Option<NodeId> {
        self.focus_node
    }

    pub fn set_hover_node(&mut self, node: Option<NodeId>) -> Result<()> {
        if let Some(id) = node {
            self.node(id)?;
        }
        if self.hover_node != node {
            self.hover_node = node;
            self.revision = self.revision.wrapping_add(1);
        }
        Ok(())
    }

    pub fn hover_node(&self) -> Option<NodeId> {
        self.hover_node
    }

    /// All `(host, shadow_root)` pairs currently attached to elements.
    pub fn shadow_root_pairs(&self) -> Vec<(NodeId, NodeId)> {
        let mut pairs: Vec<(NodeId, NodeId)> = self
            .shadow_roots
            .iter()
            .map(|(host, root)| (*host, *root))
            .collect();
        pairs.sort_by_key(|(_, root)| (root.index(), root.generation()));
        pairs
    }

    /// Nearest closed shadow root containing `node`, crossing nested shadow
    /// boundaries through hosts.
    pub fn closed_shadow_root_ancestor(&self, node: NodeId) -> Option<NodeId> {
        let mut current = node;
        for _ in 0..1_000 {
            let root = self.tree_root(current).ok()?;
            match self.node(root).ok()?.kind() {
                NodeKind::ShadowRoot(shadow) => {
                    if shadow.mode == ShadowRootMode::Closed {
                        return Some(root);
                    }
                    current = shadow.host?;
                }
                _ => return None,
            }
        }
        None
    }

    /// Parent in the composed (shadow-crossing) tree, used for event paths.
    pub fn composed_parent(&self, id: NodeId) -> Result<Option<NodeId>> {
        match self.node(id)?.kind() {
            NodeKind::ShadowRoot(shadow) => Ok(shadow.host),
            _ => self.parent(id),
        }
    }

    /// Root of the node's own tree: Document, ShadowRoot, or detached root.
    pub fn tree_root(&self, id: NodeId) -> Result<NodeId> {
        let mut current = id;
        for _ in 0..1_000_000 {
            match self.parent(current)? {
                Some(parent) => current = parent,
                None => return Ok(current),
            }
        }
        Err(DomError::Limit("tree depth exceeded while finding root"))
    }

    /// Retarget an event target for a listener on `current_target`: listeners
    /// outside a shadow tree see the shadow host instead of its internal node.
    pub fn retarget(&self, target: NodeId, current_target: NodeId) -> Result<NodeId> {
        let current_root = self.tree_root(current_target)?;
        let mut candidate = target;
        for _ in 0..1_000 {
            let candidate_root = self.tree_root(candidate)?;
            if candidate_root == current_root {
                return Ok(candidate);
            }
            match self.node(candidate_root)?.kind() {
                NodeKind::ShadowRoot(shadow) => match shadow.host {
                    Some(host) => candidate = host,
                    None => return Ok(candidate),
                },
                _ => return Ok(candidate),
            }
        }
        Ok(candidate)
    }

    fn slot_name(&self, slot: NodeId) -> String {
        self.get_attribute(slot, "name")
            .ok()
            .flatten()
            .unwrap_or_default()
            .trim()
            .to_string()
    }

    fn find_slots_in(&self, root: NodeId) -> Vec<NodeId> {
        let mut slots = Vec::new();
        let mut stack = vec![root];
        while let Some(current) = stack.pop() {
            let Ok(node) = self.node(current) else {
                continue;
            };
            if let NodeKind::Element(element) = node.kind() {
                if element.tag_name == "slot" {
                    slots.push(current);
                }
            }
            for child in node.children().iter().rev() {
                stack.push(*child);
            }
        }
        slots
    }

    fn shadow_root_host_of_subtree(&self, node: NodeId) -> Option<(NodeId, NodeId)> {
        let root = self.tree_root(node).ok()?;
        match self.node(root).ok()?.kind() {
            NodeKind::ShadowRoot(shadow) => shadow.host.map(|host| (root, host)),
            _ => None,
        }
    }

    fn slot_for_host_child(&self, host: NodeId, child: NodeId) -> Option<NodeId> {
        let shadow_root = self.shadow_roots.get(&host).copied()?;
        let wanted_name = match self.node(child).ok()?.kind() {
            NodeKind::Element(element) => {
                let _ = element;
                self.get_attribute(child, "slot")
                    .ok()
                    .flatten()
                    .unwrap_or_default()
                    .trim()
                    .to_string()
            }
            NodeKind::Text(_) => String::new(),
            _ => return None,
        };
        let slots = self.find_slots_in(shadow_root);
        slots
            .into_iter()
            .find(|slot| self.slot_name(*slot) == wanted_name)
    }

    /// All slot elements reachable from the document tree and attached shadow
    /// roots. Used by the JS layer to detect slot distribution changes.
    pub fn all_slot_nodes(&self) -> Vec<NodeId> {
        let mut slots = Vec::new();
        let mut roots = vec![self.root()];
        roots.extend(self.shadow_roots.values().copied());
        for root in roots {
            for slot in self.find_slots_in(root) {
                if !slots.contains(&slot) {
                    slots.push(slot);
                }
            }
        }
        slots
    }

    /// Distribute a host's light-DOM children into the matching slot.
    pub fn assigned_nodes_for_slot(&self, slot: NodeId, flatten: bool) -> Result<Vec<NodeId>> {
        let (_, host) = match self.shadow_root_host_of_subtree(slot) {
            Some(pair) => pair,
            None => return Ok(Vec::new()),
        };
        let mut assigned = Vec::new();
        for child in self.children(host)? {
            if self.slot_for_host_child(host, *child) == Some(slot) {
                assigned.push(*child);
            }
        }
        if assigned.is_empty() && flatten {
            return Ok(self.children(slot)?.to_vec());
        }
        Ok(assigned)
    }

    pub fn assigned_slot(&self, node: NodeId) -> Option<NodeId> {
        let host = self.parent(node).ok().flatten()?;
        self.slot_for_host_child(host, node)
    }

    /// Children in the flattened (shadow-crossing) tree: shadow roots replace
    /// their host's light children, and slots yield assigned nodes (or their
    /// fallback children when nothing is assigned).
    pub fn flattened_children(&self, node: NodeId) -> Result<Vec<NodeId>> {
        if let Some(shadow_root) = self.shadow_roots.get(&node).copied() {
            return Ok(self.children(shadow_root)?.to_vec());
        }
        if let Ok(node_ref) = self.node(node) {
            if let NodeKind::Element(element) = node_ref.kind() {
                if element.tag_name == "slot" {
                    let assigned = self.assigned_nodes_for_slot(node, false)?;
                    if !assigned.is_empty() {
                        return Ok(assigned);
                    }
                }
            }
        }
        Ok(self.children(node)?.to_vec())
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

#[derive(Clone, Debug, PartialEq, Eq)]
enum AttributeOperator {
    Exists,
    Equals,
    Prefix,
    Suffix,
    Substring,
    Includes,
    Dash,
}

#[derive(Clone, Debug)]
struct AttributeSelector {
    name: String,
    operator: AttributeOperator,
    value: String,
    case_insensitive: bool,
}

#[derive(Clone, Debug)]
struct PseudoSelector {
    name: String,
    argument: Option<String>,
}

#[derive(Clone, Debug, Default)]
struct SimpleSelector {
    universal: bool,
    tag: Option<String>,
    id: Option<String>,
    classes: Vec<String>,
    attributes: Vec<AttributeSelector>,
    pseudos: Vec<PseudoSelector>,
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
    let mut simple = SimpleSelector::default();
    let mut has_any = false;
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
            simple.id = Some(value);
            has_any = true;
            i = next;
        } else if ch == '.' {
            i += 1;
            let (value, next) = parse_identifier(selector, i);
            if value.is_empty() {
                return Err(DomError::InvalidName);
            }
            simple.classes.push(value);
            has_any = true;
            i = next;
        } else if ch == '[' {
            let close = find_matching_bracket(selector, i).ok_or(DomError::InvalidName)?;
            let content = selector[i + 1..close].trim();
            simple.attributes.push(parse_attribute_selector(content));
            has_any = true;
            i = close + 1;
        } else if ch == '*' {
            i += 1;
            simple.universal = true;
            has_any = true;
        } else if ch == ':' {
            let (pseudo, next) = parse_pseudo(selector, i)?;
            simple.pseudos.push(pseudo);
            has_any = true;
            i = next;
        } else {
            let (value, next) = parse_identifier(selector, i);
            if value.is_empty() {
                return Err(DomError::InvalidName);
            }
            simple.tag = Some(value);
            has_any = true;
            i = next;
        }
    }
    if !has_any {
        return Err(DomError::InvalidName);
    }
    Ok((
        CompoundSelector {
            simples: vec![simple],
        },
        i,
    ))
}

fn find_matching_bracket(selector: &str, start: usize) -> Option<usize> {
    let mut quote: Option<char> = None;
    let mut depth = 0i32;
    for (offset, ch) in selector[start..].char_indices() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => {}
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None if ch == '[' => depth += 1,
            None if ch == ']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(start + offset);
                }
            }
            _ => {}
        }
    }
    None
}

fn parse_attribute_selector(content: &str) -> AttributeSelector {
    let mut name = content.trim().to_string();
    let mut operator = AttributeOperator::Exists;
    let mut value = String::new();
    for (token, op) in [
        ("^=", AttributeOperator::Prefix),
        ("$=", AttributeOperator::Suffix),
        ("*=", AttributeOperator::Substring),
        ("~=", AttributeOperator::Includes),
        ("|=", AttributeOperator::Dash),
        ("=", AttributeOperator::Equals),
    ] {
        if let Some(pos) = content.find(token) {
            name = content[..pos].trim().to_string();
            value = content[pos + token.len()..].trim().to_string();
            operator = op;
            break;
        }
    }
    let mut case_insensitive = false;
    if operator != AttributeOperator::Exists {
        let trimmed = value.trim_end();
        if trimmed.len() >= 2 {
            let last = trimmed.as_bytes()[trimmed.len() - 1];
            if last == b'i' || last == b'I' {
                let before = trimmed[..trimmed.len() - 1].trim_end();
                if before.ends_with('"') || before.ends_with('\'') || !before.is_empty() {
                    let candidate = before.trim();
                    if candidate.ends_with('"')
                        || candidate.ends_with('\'')
                        || candidate.chars().all(|c| !c.is_whitespace())
                    {
                        case_insensitive = true;
                        value = before.to_string();
                    }
                }
            }
        }
        value = value
            .trim()
            .trim_matches('"')
            .trim_matches('\'')
            .to_string();
    }
    AttributeSelector {
        name: name.to_ascii_lowercase(),
        operator,
        value,
        case_insensitive,
    }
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

fn parse_pseudo(text: &str, start: usize) -> Result<(PseudoSelector, usize)> {
    let mut i = start;
    if !text[i..].starts_with(':') {
        return Err(DomError::InvalidName);
    }
    i += 1;
    let mut element_pseudo = false;
    if i < text.len() && text.as_bytes()[i] == b':' {
        i += 1;
        element_pseudo = true;
    }
    let (name, next) = parse_identifier(text, i);
    if name.is_empty() {
        return Err(DomError::InvalidName);
    }
    i = next;
    let mut argument = None;
    if i < text.len() && text.as_bytes()[i] == b'(' {
        let arg_start = i + 1;
        let mut depth = 0i32;
        let mut quote: Option<char> = None;
        let mut end = None;
        for (offset, ch) in text[i..].char_indices() {
            match quote {
                Some(q) if ch == q => quote = None,
                Some(_) => {}
                None if ch == '"' || ch == '\'' => quote = Some(ch),
                None if ch == '(' => depth += 1,
                None if ch == ')' => {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(i + offset);
                        break;
                    }
                }
                _ => {}
            }
        }
        let close = end.ok_or(DomError::InvalidName)?;
        argument = Some(text[arg_start..close].trim().to_string());
        i = close + 1;
    }
    let name = if element_pseudo {
        format!("::{}", name.to_ascii_lowercase())
    } else {
        name.to_ascii_lowercase()
    };
    Ok((PseudoSelector { name, argument }, i))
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
    for node in all_descendants(document, root) {
        if matches_steps_at(document, node, steps, steps.len() - 1) && !out.contains(&node) {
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

fn matches_steps_at(
    document: &Document,
    node: NodeId,
    steps: &[SelectorStep],
    index: usize,
) -> bool {
    if !matches_compound(document, node, &steps[index].compound) {
        return false;
    }
    if index == 0 {
        return true;
    }
    match steps[index].combinator {
        Combinator::Descendant => {
            let mut current = document.parent(node).ok().flatten();
            while let Some(parent) = current {
                if matches_steps_at(document, parent, steps, index - 1) {
                    return true;
                }
                current = document.parent(parent).ok().flatten();
            }
            false
        }
        Combinator::Child => document
            .parent(node)
            .ok()
            .flatten()
            .map(|parent| matches_steps_at(document, parent, steps, index - 1))
            .unwrap_or(false),
        Combinator::NextSibling => previous_element_sibling(document, node)
            .map(|sibling| matches_steps_at(document, sibling, steps, index - 1))
            .unwrap_or(false),
        Combinator::SubsequentSibling => {
            let mut current = previous_element_sibling(document, node);
            while let Some(sibling) = current {
                if matches_steps_at(document, sibling, steps, index - 1) {
                    return true;
                }
                current = previous_element_sibling(document, sibling);
            }
            false
        }
    }
}

fn previous_element_sibling(document: &Document, node: NodeId) -> Option<NodeId> {
    let mut current = document.previous_sibling(node).ok().flatten();
    while let Some(sibling) = current {
        if document
            .node(sibling)
            .map(|n| n.kind().is_element())
            .unwrap_or(false)
        {
            return Some(sibling);
        }
        current = document.previous_sibling(sibling).ok().flatten();
    }
    None
}

fn next_element_sibling(document: &Document, node: NodeId) -> Option<NodeId> {
    let mut current = document.next_sibling(node).ok().flatten();
    while let Some(sibling) = current {
        if document
            .node(sibling)
            .map(|n| n.kind().is_element())
            .unwrap_or(false)
        {
            return Some(sibling);
        }
        current = document.next_sibling(sibling).ok().flatten();
    }
    None
}

fn element_siblings(document: &Document, node: NodeId) -> Vec<NodeId> {
    let Some(parent) = document.parent(node).ok().flatten() else {
        return vec![node];
    };
    document
        .children(parent)
        .unwrap_or(&[])
        .iter()
        .copied()
        .filter(|child| {
            document
                .node(*child)
                .map(|n| n.kind().is_element())
                .unwrap_or(false)
        })
        .collect()
}

fn matches_compound(document: &Document, node: NodeId, compound: &CompoundSelector) -> bool {
    let Ok(node_ref) = document.node(node) else {
        return false;
    };
    let NodeKind::Element(element) = node_ref.kind() else {
        return false;
    };
    compound
        .simples
        .iter()
        .all(|simple| matches_simple(document, node, element, simple))
}

fn matches_simple(
    document: &Document,
    node_id: NodeId,
    element: &ElementData,
    simple: &SimpleSelector,
) -> bool {
    if let Some(tag) = &simple.tag {
        if element.tag_name != *tag && element.tag_name != tag.to_ascii_lowercase() {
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
    for selector in &simple.attributes {
        let Some(actual) = element.attributes.get(&selector.name) else {
            return false;
        };
        let (actual_cmp, expected_cmp);
        let (actual, expected) = if selector.case_insensitive {
            actual_cmp = actual.to_ascii_lowercase();
            expected_cmp = selector.value.to_ascii_lowercase();
            (actual_cmp.as_str(), expected_cmp.as_str())
        } else {
            (actual, selector.value.as_str())
        };
        let matched = match selector.operator {
            AttributeOperator::Exists => true,
            AttributeOperator::Equals => actual == expected,
            AttributeOperator::Prefix => actual.starts_with(expected),
            AttributeOperator::Suffix => actual.ends_with(expected),
            AttributeOperator::Substring => actual.contains(expected),
            AttributeOperator::Includes => {
                !expected.is_empty() && actual.split_whitespace().any(|part| part == expected)
            }
            AttributeOperator::Dash => {
                actual == expected || actual.starts_with(&format!("{expected}-"))
            }
        };
        if !matched {
            return false;
        }
    }
    for pseudo in &simple.pseudos {
        if !matches_pseudo(document, node_id, element, pseudo) {
            return false;
        }
    }
    true
}

fn parse_nth(argument: &str) -> Option<(i32, i32)> {
    let text = argument
        .trim()
        .to_ascii_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>();
    if text == "odd" {
        return Some((2, 1));
    }
    if text == "even" {
        return Some((2, 0));
    }
    if let Ok(value) = text.parse::<i32>() {
        return Some((0, value));
    }
    let n_pos = text.find('n')?;
    let a_part = &text[..n_pos];
    let a = match a_part {
        "" | "+" => 1,
        "-" => -1,
        other => other.parse::<i32>().ok()?,
    };
    let rest = &text[n_pos + 1..];
    let b = if rest.is_empty() {
        0
    } else {
        rest.parse::<i32>().ok()?
    };
    Some((a, b))
}

fn nth_matches(position: i32, a: i32, b: i32) -> bool {
    if a == 0 {
        return position == b;
    }
    if a > 0 {
        position >= b && (position - b) % a == 0
    } else {
        position <= b && (b - position) % (-a) == 0
    }
}

fn selector_matches_node(document: &Document, node: NodeId, selector: &str) -> bool {
    let selector = selector.trim();
    if selector.is_empty() {
        return false;
    }
    let Ok(steps) = parse_selector(selector) else {
        return false;
    };
    if steps.is_empty() {
        return false;
    }
    matches_steps_at(document, node, &steps, steps.len() - 1)
}

fn selector_list_matches_node(document: &Document, node: NodeId, selector_list: &str) -> bool {
    split_top_level(selector_list, ',')
        .into_iter()
        .any(|part| selector_matches_node(document, node, part))
}

fn matches_pseudo(
    document: &Document,
    node_id: NodeId,
    element: &ElementData,
    pseudo: &PseudoSelector,
) -> bool {
    let name = pseudo.name.as_str();
    let siblings = element_siblings(document, node_id);
    let position = siblings
        .iter()
        .position(|id| *id == node_id)
        .map(|idx| idx as i32 + 1)
        .unwrap_or(0);
    let type_siblings: Vec<NodeId> = siblings
        .iter()
        .copied()
        .filter(|id| {
            document
                .node(*id)
                .ok()
                .map(|n| match n.kind() {
                    NodeKind::Element(other) => other.tag_name == element.tag_name,
                    _ => false,
                })
                .unwrap_or(false)
        })
        .collect();
    let type_position = type_siblings
        .iter()
        .position(|id| *id == node_id)
        .map(|idx| idx as i32 + 1)
        .unwrap_or(0);
    match name {
        "first-child" => position == 1,
        "last-child" => position == siblings.len() as i32,
        "only-child" => siblings.len() == 1 && position == 1,
        "nth-child" => pseudo
            .argument
            .as_deref()
            .and_then(parse_nth)
            .map(|(a, b)| nth_matches(position, a, b))
            .unwrap_or(false),
        "nth-last-child" => pseudo
            .argument
            .as_deref()
            .and_then(parse_nth)
            .map(|(a, b)| nth_matches(siblings.len() as i32 - position + 1, a, b))
            .unwrap_or(false),
        "first-of-type" => type_position == 1,
        "last-of-type" => type_position == type_siblings.len() as i32,
        "only-of-type" => type_siblings.len() == 1 && type_position == 1,
        "nth-of-type" => pseudo
            .argument
            .as_deref()
            .and_then(parse_nth)
            .map(|(a, b)| nth_matches(type_position, a, b))
            .unwrap_or(false),
        "nth-last-of-type" => pseudo
            .argument
            .as_deref()
            .and_then(parse_nth)
            .map(|(a, b)| nth_matches(type_siblings.len() as i32 - type_position + 1, a, b))
            .unwrap_or(false),
        "empty" => document
            .node(node_id)
            .map(|node| {
                node.children().iter().all(|child| {
                    document
                        .node(*child)
                        .map(|child_node| match child_node.kind() {
                            NodeKind::Element(_) => false,
                            NodeKind::Text(text) => text.is_empty(),
                            _ => true,
                        })
                        .unwrap_or(false)
                })
            })
            .unwrap_or(false),
        "root" => document.document_element() == Some(node_id),
        "not" => !pseudo
            .argument
            .as_deref()
            .map(|arg| selector_list_matches_node(document, node_id, arg))
            .unwrap_or(false),
        "is" | "where" | "matches" => pseudo
            .argument
            .as_deref()
            .map(|arg| selector_list_matches_node(document, node_id, arg))
            .unwrap_or(false),
        "has" => {
            let Some(arg) = pseudo.argument.as_deref() else {
                return false;
            };
            let arg = arg.trim();
            if let Some(rest) = arg.strip_prefix('>') {
                return document
                    .children(node_id)
                    .unwrap_or(&[])
                    .iter()
                    .any(|child| selector_list_matches_node(document, *child, rest));
            }
            if let Some(rest) = arg.strip_prefix('+') {
                return next_element_sibling(document, node_id)
                    .map(|sib| selector_list_matches_node(document, sib, rest))
                    .unwrap_or(false);
            }
            if let Some(rest) = arg.strip_prefix('~') {
                let mut current = next_element_sibling(document, node_id);
                while let Some(sib) = current {
                    if selector_list_matches_node(document, sib, rest) {
                        return true;
                    }
                    current = next_element_sibling(document, sib);
                }
                return false;
            }
            all_descendants(document, node_id)
                .into_iter()
                .any(|descendant| selector_list_matches_node(document, descendant, arg))
        }
        "host" => {
            if document.shadow_root_for_host(node_id).is_none() {
                false
            } else {
                pseudo
                    .argument
                    .as_deref()
                    .map(|arg| selector_list_matches_node(document, node_id, arg))
                    .unwrap_or(true)
            }
        }
        "host-context" => {
            if document.shadow_root_for_host(node_id).is_none() {
                false
            } else if let Some(arg) = pseudo.argument.as_deref() {
                let mut current = Some(node_id);
                while let Some(candidate) = current {
                    if selector_list_matches_node(document, candidate, arg) {
                        return true;
                    }
                    current = document.parent(candidate).ok().flatten();
                }
                false
            } else {
                false
            }
        }
        "::slotted" | "slotted" => {
            if document.assigned_slot(node_id).is_none() {
                false
            } else {
                pseudo
                    .argument
                    .as_deref()
                    .map(|arg| selector_list_matches_node(document, node_id, arg))
                    .unwrap_or(true)
            }
        }
        "part" | "::part" => {
            let Some(arg) = pseudo.argument.as_deref() else {
                return false;
            };
            let parts = document
                .get_attribute(node_id, "part")
                .ok()
                .flatten()
                .unwrap_or_default();
            arg.split_whitespace()
                .any(|wanted| parts.split_whitespace().any(|part| part == wanted))
        }
        "focus" | "focus-visible" => document.focus_node() == Some(node_id),
        "focus-within" => document
            .focus_node()
            .map(|focus| document.contains(node_id, focus).unwrap_or(false))
            .unwrap_or(false),
        "hover" => document
            .hover_node()
            .map(|hover| document.contains(node_id, hover).unwrap_or(false))
            .unwrap_or(false),
        "active" => document.hover_node() == Some(node_id),
        "link" | "any-link" => element.tag_name == "a" && element.attributes.contains("href"),
        "checked" => {
            element.attributes.contains("checked")
                || (element.tag_name == "option" && element.attributes.contains("selected"))
        }
        "disabled" => element.attributes.contains("disabled"),
        "enabled" => {
            matches!(
                element.tag_name.as_str(),
                "button" | "input" | "select" | "textarea" | "option" | "optgroup" | "fieldset"
            ) && !element.attributes.contains("disabled")
        }
        "required" => element.attributes.contains("required"),
        "optional" => {
            matches!(element.tag_name.as_str(), "input" | "select" | "textarea")
                && !element.attributes.contains("required")
        }
        _ => false,
    }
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
        assert_eq!(
            doc.create_text("long"),
            Err(DomError::Limit("max_text_bytes"))
        );
        let child = doc.create_element("div").expect("child");
        doc.append_child(doc.root(), body).expect("body");
        assert_eq!(
            doc.append_child(body, child),
            Err(DomError::Limit("max_depth"))
        );
        // The arena already contains the Document + body + child.
        assert_eq!(
            doc.create_element("span"),
            Err(DomError::Limit("max_nodes"))
        );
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
        assert_eq!(
            doc.compare_document_position(a, b).unwrap(),
            DOCUMENT_POSITION_FOLLOWING
        );
        assert_eq!(
            doc.compare_document_position(b, a).unwrap(),
            DOCUMENT_POSITION_PRECEDING
        );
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
