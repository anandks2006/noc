//! QuickJS bindings for the Rust DOM core.
//!
//! Phase 3 of the shared DOM rewrite. JavaScript objects are thin wrappers
//! around stable handles; every mutation goes into the Rust document and
//! wrapper identity is cached per handle. The DOM API itself is installed from
//! JavaScript calling handle-based native functions, which keeps the Rust side
//! free of rquickjs `This`/`Ctx` capture lifetimes.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use rquickjs::{Ctx, Function, Result as QjsResult};

use crate::dom::{Document, NodeId};

type SharedDocument = Rc<RefCell<Document>>;

struct RegistryState {
    next_handle: usize,
    handle_to_node: HashMap<usize, NodeId>,
    node_to_handle: HashMap<NodeId, usize>,
}

struct HandleRegistry {
    document: SharedDocument,
    state: RefCell<RegistryState>,
}

impl HandleRegistry {
    fn new(document: SharedDocument) -> Self {
        let root = document.borrow().root();
        let mut state = RegistryState {
            next_handle: 1,
            handle_to_node: HashMap::new(),
            node_to_handle: HashMap::new(),
        };
        state.handle_to_node.insert(0, root);
        state.node_to_handle.insert(root, 0);
        Self {
            document,
            state: RefCell::new(state),
        }
    }

    fn handle_for(&self, id: NodeId) -> usize {
        let mut state = self.state.borrow_mut();
        if let Some(&handle) = state.node_to_handle.get(&id) {
            return handle;
        }
        let handle = state.next_handle;
        state.next_handle += 1;
        state.handle_to_node.insert(handle, id);
        state.node_to_handle.insert(id, handle);
        handle
    }

    fn node_for(&self, handle: usize) -> Option<NodeId> {
        self.state.borrow().handle_to_node.get(&handle).copied()
    }
}

pub fn install_dom_bindings(ctx: &Ctx<'_>, document: SharedDocument) -> QjsResult<()> {
    let registry = Rc::new(HandleRegistry::new(document));
    register_native_functions(ctx, registry)?;

    ctx.eval::<(), _>(r#"
        var __node_cache__ = {};

        function Node(handle) { this.__handle__ = handle; }
        var NodeProto = Node.prototype;

        function Element(handle) { Node.call(this, handle); }
        Element.prototype = Object.create(NodeProto);
        var ElementProto = Element.prototype;

        function Document(handle) { Node.call(this, handle); }
        Document.prototype = Object.create(NodeProto);
        var DocumentProto = Document.prototype;

        function __wrap__(handle) {
            if (__node_cache__[handle] !== undefined) return __node_cache__[handle];
            var nodeType = __rust_node_type__(handle);
            var proto = (nodeType === 1) ? ElementProto : (nodeType === 9 ? DocumentProto : NodeProto);
            var node = Object.create(proto);
            node.__handle__ = handle;
            __node_cache__[handle] = node;
            return node;
        }

        NodeProto.nodeType = 0;
        NodeProto.__nodeType__ = function () { return __rust_node_type__(this.__handle__); };
        NodeProto.__nodeName__ = function () { return __rust_node_name__(this.__handle__); };
        NodeProto.__parentNode__ = function () { var h = __rust_parent_node__(this.__handle__); return h < 0 ? null : __wrap__(h); };
        NodeProto.__firstChild__ = function () { var h = __rust_first_child__(this.__handle__); return h < 0 ? null : __wrap__(h); };
        NodeProto.__lastChild__ = function () { var h = __rust_last_child__(this.__handle__); return h < 0 ? null : __wrap__(h); };
        NodeProto.__nextSibling__ = function () { var h = __rust_next_sibling__(this.__handle__); return h < 0 ? null : __wrap__(h); };
        NodeProto.__previousSibling__ = function () { var h = __rust_previous_sibling__(this.__handle__); return h < 0 ? null : __wrap__(h); };
        NodeProto.__children__ = function () {
            var handles = __rust_children__(this.__handle__);
            var result = [];
            for (var i = 0; i < handles.length; i++) result.push(__wrap__(handles[i]));
            return result;
        };
        NodeProto.__childNodes__ = function () {
            var handles = __rust_child_nodes__(this.__handle__);
            var result = [];
            for (var i = 0; i < handles.length; i++) result.push(__wrap__(handles[i]));
            return result;
        };
        NodeProto.__textContent__ = function () { return __rust_text_content__(this.__handle__); };
        NodeProto.__setTextContent__ = function (value) { __rust_set_text_content__(this.__handle__, String(value)); };

        NodeProto.appendChild = function (child) {
            __rust_append_child__(this.__handle__, child.__handle__);
            return child;
        };
        NodeProto.removeChild = function (child) {
            __rust_remove_child__(this.__handle__, child.__handle__);
            return child;
        };
        NodeProto.insertBefore = function (child, reference) {
            var ref = (reference === null || reference === undefined) ? -1 : reference.__handle__;
            __rust_insert_before__(this.__handle__, child.__handle__, ref);
            return child;
        };
        NodeProto.replaceChild = function (newChild, oldChild) {
            __rust_replace_child__(this.__handle__, newChild.__handle__, oldChild.__handle__);
            return oldChild;
        };
        NodeProto.remove = function () { __rust_remove__(this.__handle__); };
        NodeProto.cloneNode = function (deep) {
            var handle = __rust_clone_node__(this.__handle__, !!deep);
            return __wrap__(handle);
        };
        NodeProto.contains = function (other) {
            return __rust_contains__(this.__handle__, other.__handle__);
        };
        NodeProto.querySelector = function (selector) {
            var handle = __rust_query_selector__(this.__handle__, String(selector));
            return handle < 0 ? null : __wrap__(handle);
        };
        NodeProto.querySelectorAll = function (selector) {
            var handles = __rust_query_selector_all__(this.__handle__, String(selector));
            var result = [];
            for (var i = 0; i < handles.length; i++) result.push(__wrap__(handles[i]));
            return result;
        };

        ElementProto.__tagName__ = function () { return __rust_tag_name__(this.__handle__); };
        ElementProto.getAttribute = function (name) { return __rust_get_attribute__(this.__handle__, String(name)); };
        ElementProto.setAttribute = function (name, value) { __rust_set_attribute__(this.__handle__, String(name), String(value)); };
        ElementProto.hasAttribute = function (name) { return __rust_has_attribute__(this.__handle__, String(name)); };
        ElementProto.removeAttribute = function (name) { __rust_remove_attribute__(this.__handle__, String(name)); };
        ElementProto.__id__ = function () { return __rust_get_attribute__(this.__handle__, 'id') || ''; };
        ElementProto.__setId__ = function (value) { __rust_set_attribute__(this.__handle__, 'id', String(value)); };
        ElementProto.__className__ = function () { return __rust_get_attribute__(this.__handle__, 'class') || ''; };
        ElementProto.__setClassName__ = function (value) { __rust_set_attribute__(this.__handle__, 'class', String(value)); };

        DocumentProto.__createElement__ = function (tag) { return __wrap__(__rust_create_element__(String(tag))); };
        DocumentProto.__createTextNode__ = function (text) { return __wrap__(__rust_create_text__(String(text))); };
        DocumentProto.__createDocumentFragment__ = function () { return __wrap__(__rust_create_document_fragment__()); };
        DocumentProto.__getElementById__ = function (id) {
            var handle = __rust_get_element_by_id__(String(id));
            return handle < 0 ? null : __wrap__(handle);
        };
        DocumentProto.__querySelector__ = function (selector) {
            var handle = __rust_query_selector__(this.__handle__, String(selector));
            return handle < 0 ? null : __wrap__(handle);
        };
        DocumentProto.__querySelectorAll__ = function (selector) {
            var handles = __rust_query_selector_all__(this.__handle__, String(selector));
            var result = [];
            for (var i = 0; i < handles.length; i++) result.push(__wrap__(handles[i]));
            return result;
        };
        DocumentProto.__body__ = function () { return __wrap__(__rust_body__()); };
        DocumentProto.__head__ = function () { return __wrap__(__rust_head__()); };
        DocumentProto.__documentElement__ = function () { return __wrap__(__rust_document_element__()); };

        DocumentProto.createElement = DocumentProto.__createElement__;
        DocumentProto.createTextNode = DocumentProto.__createTextNode__;
        DocumentProto.createDocumentFragment = DocumentProto.__createDocumentFragment__;
        DocumentProto.getElementById = DocumentProto.__getElementById__;
        DocumentProto.querySelector = DocumentProto.__querySelector__;
        DocumentProto.querySelectorAll = DocumentProto.__querySelectorAll__;

        Object.defineProperty(NodeProto, 'nodeType', { get: function () { return this.__nodeType__(); } });
        Object.defineProperty(NodeProto, 'nodeName', { get: function () { return this.__nodeName__(); } });
        Object.defineProperty(NodeProto, 'parentNode', { get: function () { return this.__parentNode__(); } });
        Object.defineProperty(NodeProto, 'firstChild', { get: function () { return this.__firstChild__(); } });
        Object.defineProperty(NodeProto, 'lastChild', { get: function () { return this.__lastChild__(); } });
        Object.defineProperty(NodeProto, 'nextSibling', { get: function () { return this.__nextSibling__(); } });
        Object.defineProperty(NodeProto, 'previousSibling', { get: function () { return this.__previousSibling__(); } });
        Object.defineProperty(NodeProto, 'children', { get: function () { return this.__children__(); } });
        Object.defineProperty(NodeProto, 'childNodes', { get: function () { return this.__childNodes__(); } });
        Object.defineProperty(NodeProto, 'textContent', {
            get: function () { return this.__textContent__(); },
            set: function (value) { this.__setTextContent__(String(value)); }
        });
        Object.defineProperty(ElementProto, 'tagName', { get: function () { return this.__tagName__(); } });
        Object.defineProperty(ElementProto, 'id', {
            get: function () { return this.__id__(); },
            set: function (value) { this.__setId__(String(value)); }
        });
        Object.defineProperty(ElementProto, 'className', {
            get: function () { return this.__className__(); },
            set: function (value) { this.__setClassName__(String(value)); }
        });
        Object.defineProperty(DocumentProto, 'documentElement', { get: function () { return this.__documentElement__(); } });
        Object.defineProperty(DocumentProto, 'head', { get: function () { return this.__head__(); } });
        Object.defineProperty(DocumentProto, 'body', { get: function () { return this.__body__(); } });

        // Event system. Listener storage is keyed by the stable node handle;
        // propagation paths are computed by Rust so moved/detached nodes behave
        // correctly.
        var __listeners__ = {};

        function Event(type, options) {
            options = options || {};
            this.type = String(type);
            this.bubbles = !!options.bubbles;
            this.cancelable = !!options.cancelable;
            this.composed = !!options.composed;
            this.defaultPrevented = false;
            this.target = null;
            this.currentTarget = null;
            this.eventPhase = 0;
            this._stop = false;
            this._stopImmediate = false;
        }
        Event.prototype.preventDefault = function () {
            if (this.cancelable) this.defaultPrevented = true;
        };
        Event.prototype.stopPropagation = function () { this._stop = true; };
        Event.prototype.stopImmediatePropagation = function () {
            this._stop = true;
            this._stopImmediate = true;
        };
        Object.defineProperty(Event.prototype, 'cancelBubble', {
            get: function () { return this._stop; },
            set: function (value) { if (value) this._stop = true; }
        });

        function __listener_list__(handle, type) {
            var key = handle + ':' + type;
            if (!__listeners__[key]) __listeners__[key] = [];
            return __listeners__[key];
        }
        function __call_event_listeners__(target, event, phase) {
            var list = __listener_list__(target.__handle__, event.type).slice();
            for (var i = 0; i < list.length; i++) {
                var entry = list[i];
                if (phase === 'capture' && !entry.capture) continue;
                if (phase === 'bubble' && entry.capture) continue;
                if (entry.once) {
                    var current = __listener_list__(target.__handle__, event.type);
                    var index = current.indexOf(entry);
                    if (index >= 0) current.splice(index, 1);
                }
                try {
                    if (typeof entry.fn === 'function') entry.fn.call(target, event);
                    else if (entry.fn && typeof entry.fn.handleEvent === 'function') entry.fn.handleEvent(event);
                } catch (e) {
                    if (typeof console !== 'undefined' && console.error) console.error(e);
                }
                if (event._stopImmediate) break;
            }
        }
        NodeProto.addEventListener = function (type, fn, options) {
            if (!fn) return;
            type = String(type);
            var capture = options === true || !!(options && options.capture);
            var list = __listener_list__(this.__handle__, type);
            for (var i = 0; i < list.length; i++) {
                if (list[i].fn === fn && list[i].capture === capture) return;
            }
            list.push({ fn: fn, capture: capture, once: !!(options && options.once) });
        };
        NodeProto.removeEventListener = function (type, fn, options) {
            type = String(type);
            var capture = options === true || !!(options && options.capture);
            var list = __listener_list__(this.__handle__, type);
            for (var i = list.length - 1; i >= 0; i--) {
                if (list[i].fn === fn && list[i].capture === capture) list.splice(i, 1);
            }
        };
        NodeProto.dispatchEvent = function (event) {
            if (!event || !event.type) return true;
            event._stop = false;
            event._stopImmediate = false;
            event.target = this;
            var pathHandles = __rust_event_path__(this.__handle__);
            var path = [];
            for (var i = 0; i < pathHandles.length; i++) path.push(__wrap__(pathHandles[i]));
            for (var ci = 0; ci < path.length - 1; ci++) {
                event.currentTarget = path[ci];
                event.eventPhase = 1;
                __call_event_listeners__(path[ci], event, 'capture');
                if (event._stop) break;
            }
            if (!event._stop) {
                event.currentTarget = this;
                event.eventPhase = 2;
                __call_event_listeners__(this, event, 'target');
            }
            if (!event._stop && event.bubbles) {
                for (var bi = path.length - 2; bi >= 0; bi--) {
                    event.currentTarget = path[bi];
                    event.eventPhase = 3;
                    __call_event_listeners__(path[bi], event, 'bubble');
                    if (event._stop) break;
                }
            }
            event.currentTarget = null;
            event.eventPhase = 0;
            return !event.defaultPrevented;
        };
        function CustomEvent(type, options) {
            options = options || {};
            Event.call(this, type, options);
            this.detail = options.detail === undefined ? null : options.detail;
        }
        CustomEvent.prototype = Object.create(Event.prototype);
        CustomEvent.prototype.constructor = CustomEvent;

        var document = __wrap__(__rust_document_root__());
        document.body;
    "#)?;
    Ok(())
}

/// Convenience helper for tests and future pipeline integration: parse HTML
/// into the Rust DOM and install JS bindings for it.
pub fn install_dom_bindings_for_html(
    ctx: &Ctx<'_>,
    html: &str,
) -> QjsResult<Rc<RefCell<Document>>> {
    let document = crate::dom::parse::parse_html(html)
        .map_err(|error| rquickjs::Error::new_loading_message("DOM", error.to_string()))?;
    let shared = Rc::new(RefCell::new(document));
    install_dom_bindings(ctx, shared.clone())?;
    Ok(shared)
}

fn register_native_functions(ctx: &Ctx<'_>, registry: Rc<HandleRegistry>) -> QjsResult<()> {
    macro_rules! native {
        ($name:expr, $closure:expr) => {
            ctx.globals().set($name, Function::new(ctx.clone(), $closure)?)?;
        };
    }

    native!("__rust_node_type__", {
        let registry = registry.clone();
        move |handle: f64| -> i32 {
            match registry.node_for(handle as usize) {
                Some(id) => registry
                    .document
                    .borrow()
                    .node(id)
                    .map(|node| node_type_of(node.kind()))
                    .unwrap_or(0),
                None => 0,
            }
        }
    });

    native!("__rust_node_name__", {
        let registry = registry.clone();
        move |handle: f64| -> String {
            let Some(id) = registry.node_for(handle as usize) else {
                return String::new();
            };
            let document = registry.document.borrow();
            let Some(node) = document.node(id).ok() else {
                return String::new();
            };
            match node.kind() {
                crate::dom::node::NodeKind::Element(element) => element.tag_name.to_ascii_uppercase(),
                crate::dom::node::NodeKind::Text(_) => "#text".to_string(),
                crate::dom::node::NodeKind::Comment(_) => "#comment".to_string(),
                crate::dom::node::NodeKind::Document => "#document".to_string(),
                crate::dom::node::NodeKind::DocumentType(data) => data.name.clone(),
                crate::dom::node::NodeKind::DocumentFragment => "#document-fragment".to_string(),
                crate::dom::node::NodeKind::ShadowRoot(_) => "#shadow-root".to_string(),
            }
        }
    });

    native!("__rust_text_content__", {
        let registry = registry.clone();
        move |handle: f64| -> String {
            let Some(id) = registry.node_for(handle as usize) else {
                return String::new();
            };
            registry.document.borrow().text_content(id).unwrap_or_default()
        }
    });

    native!("__rust_set_text_content__", {
        let registry = registry.clone();
        move |handle: f64, value: String| {
            let Some(id) = registry.node_for(handle as usize) else {
                return;
            };
            let _ = registry.document.borrow_mut().set_text_content(id, &value);
        }
    });

    native!("__rust_parent_node__", {
        let registry = registry.clone();
        move |handle: f64| -> f64 {
            let Some(id) = registry.node_for(handle as usize) else {
                return -1.0;
            };
            let parent = registry.document.borrow().parent(id).ok().flatten();
            match parent {
                Some(parent_id) => registry.handle_for(parent_id) as f64,
                None => -1.0,
            }
        }
    });

    native!("__rust_first_child__", {
        let registry = registry.clone();
        move |handle: f64| -> f64 {
            let Some(id) = registry.node_for(handle as usize) else {
                return -1.0;
            };
            let child = registry.document.borrow().first_child(id).ok().flatten();
            match child {
                Some(child_id) => registry.handle_for(child_id) as f64,
                None => -1.0,
            }
        }
    });

    native!("__rust_last_child__", {
        let registry = registry.clone();
        move |handle: f64| -> f64 {
            let Some(id) = registry.node_for(handle as usize) else {
                return -1.0;
            };
            let child = registry.document.borrow().last_child(id).ok().flatten();
            match child {
                Some(child_id) => registry.handle_for(child_id) as f64,
                None => -1.0,
            }
        }
    });

    native!("__rust_next_sibling__", {
        let registry = registry.clone();
        move |handle: f64| -> f64 {
            let Some(id) = registry.node_for(handle as usize) else {
                return -1.0;
            };
            let sibling = registry.document.borrow().next_sibling(id).ok().flatten();
            match sibling {
                Some(sibling_id) => registry.handle_for(sibling_id) as f64,
                None => -1.0,
            }
        }
    });

    native!("__rust_previous_sibling__", {
        let registry = registry.clone();
        move |handle: f64| -> f64 {
            let Some(id) = registry.node_for(handle as usize) else {
                return -1.0;
            };
            let sibling = registry.document.borrow().previous_sibling(id).ok().flatten();
            match sibling {
                Some(sibling_id) => registry.handle_for(sibling_id) as f64,
                None => -1.0,
            }
        }
    });

    native!("__rust_children__", {
        let registry = registry.clone();
        move |handle: f64| -> Vec<f64> {
            let Some(id) = registry.node_for(handle as usize) else {
                return Vec::new();
            };
            let children: Vec<NodeId> = registry
                .document
                .borrow()
                .children(id)
                .map(|children| children.to_vec())
                .unwrap_or_default();
            let elements: Vec<NodeId> = children
                .into_iter()
                .filter(|child_id| {
                    registry
                        .document
                        .borrow()
                        .node(*child_id)
                        .map(|node| node.kind().is_element())
                        .unwrap_or(false)
                })
                .collect();
            elements
                .into_iter()
                .map(|child_id| registry.handle_for(child_id) as f64)
                .collect()
        }
    });

    native!("__rust_child_nodes__", {
        let registry = registry.clone();
        move |handle: f64| -> Vec<f64> {
            let Some(id) = registry.node_for(handle as usize) else {
                return Vec::new();
            };
            let children: Vec<NodeId> = registry
                .document
                .borrow()
                .children(id)
                .map(|children| children.to_vec())
                .unwrap_or_default();
            children
                .into_iter()
                .map(|child_id| registry.handle_for(child_id) as f64)
                .collect()
        }
    });

    native!("__rust_append_child__", {
        let registry = registry.clone();
        move |parent: f64, child: f64| {
            let (Some(parent_id), Some(child_id)) = (
                registry.node_for(parent as usize),
                registry.node_for(child as usize),
            ) else {
                return;
            };
            let _ = registry.document.borrow_mut().append_child(parent_id, child_id);
        }
    });

    native!("__rust_remove_child__", {
        let registry = registry.clone();
        move |parent: f64, child: f64| {
            let (Some(parent_id), Some(child_id)) = (
                registry.node_for(parent as usize),
                registry.node_for(child as usize),
            ) else {
                return;
            };
            let _ = registry.document.borrow_mut().remove_child(parent_id, child_id);
        }
    });

    native!("__rust_insert_before__", {
        let registry = registry.clone();
        move |parent: f64, child: f64, reference: f64| {
            let (Some(parent_id), Some(child_id)) = (
                registry.node_for(parent as usize),
                registry.node_for(child as usize),
            ) else {
                return;
            };
            let reference_id = if reference < 0.0 {
                None
            } else {
                registry.node_for(reference as usize)
            };
            let _ = registry
                .document
                .borrow_mut()
                .insert_before(parent_id, child_id, reference_id);
        }
    });

    native!("__rust_replace_child__", {
        let registry = registry.clone();
        move |parent: f64, new_child: f64, old_child: f64| {
            let (Some(parent_id), Some(new_id), Some(old_id)) = (
                registry.node_for(parent as usize),
                registry.node_for(new_child as usize),
                registry.node_for(old_child as usize),
            ) else {
                return;
            };
            let _ = registry
                .document
                .borrow_mut()
                .replace_child(parent_id, new_id, old_id);
        }
    });

    native!("__rust_remove__", {
        let registry = registry.clone();
        move |handle: f64| {
            let Some(id) = registry.node_for(handle as usize) else {
                return;
            };
            let parent = registry.document.borrow().parent(id).ok().flatten();
            if let Some(parent_id) = parent {
                let _ = registry.document.borrow_mut().remove_child(parent_id, id);
            }
        }
    });

    native!("__rust_clone_node__", {
        let registry = registry.clone();
        move |handle: f64, deep: bool| -> f64 {
            let Some(id) = registry.node_for(handle as usize) else {
                return -1.0;
            };
            let cloned = registry.document.borrow_mut().clone_node(id, deep);
            match cloned {
                Ok(cloned_id) => registry.handle_for(cloned_id) as f64,
                Err(_) => -1.0,
            }
        }
    });

    native!("__rust_contains__", {
        let registry = registry.clone();
        move |ancestor: f64, descendant: f64| -> bool {
            let (Some(ancestor_id), Some(descendant_id)) = (
                registry.node_for(ancestor as usize),
                registry.node_for(descendant as usize),
            ) else {
                return false;
            };
            registry
                .document
                .borrow()
                .contains(ancestor_id, descendant_id)
                .unwrap_or(false)
        }
    });

    native!("__rust_tag_name__", {
        let registry = registry.clone();
        move |handle: f64| -> String {
            let Some(id) = registry.node_for(handle as usize) else {
                return String::new();
            };
            let document = registry.document.borrow();
            document
                .node(id)
                .ok()
                .and_then(|node| match node.kind() {
                    crate::dom::node::NodeKind::Element(element) => {
                        Some(element.tag_name.to_ascii_uppercase())
                    }
                    _ => None,
                })
                .unwrap_or_default()
        }
    });

    native!("__rust_get_attribute__", {
        let registry = registry.clone();
        move |handle: f64, name: String| -> Option<String> {
            let id = registry.node_for(handle as usize)?;
            registry
                .document
                .borrow()
                .get_attribute(id, &name)
                .ok()
                .flatten()
        }
    });

    native!("__rust_set_attribute__", {
        let registry = registry.clone();
        move |handle: f64, name: String, value: String| {
            let Some(id) = registry.node_for(handle as usize) else {
                return;
            };
            let _ = registry
                .document
                .borrow_mut()
                .set_attribute(id, &name, &value);
        }
    });

    native!("__rust_has_attribute__", {
        let registry = registry.clone();
        move |handle: f64, name: String| -> bool {
            let Some(id) = registry.node_for(handle as usize) else {
                return false;
            };
            registry
                .document
                .borrow()
                .has_attribute(id, &name)
                .unwrap_or(false)
        }
    });

    native!("__rust_remove_attribute__", {
        let registry = registry.clone();
        move |handle: f64, name: String| {
            let Some(id) = registry.node_for(handle as usize) else {
                return;
            };
            let _ = registry
                .document
                .borrow_mut()
                .remove_attribute(id, &name);
        }
    });

    native!("__rust_create_element__", {
        let registry = registry.clone();
        move |tag: String| -> f64 {
            let created = registry.document.borrow_mut().create_element(&tag);
            match created {
                Ok(id) => registry.handle_for(id) as f64,
                Err(_) => -1.0,
            }
        }
    });

    native!("__rust_create_text__", {
        let registry = registry.clone();
        move |text: String| -> f64 {
            let created = registry.document.borrow_mut().create_text(&text);
            match created {
                Ok(id) => registry.handle_for(id) as f64,
                Err(_) => -1.0,
            }
        }
    });

    native!("__rust_create_document_fragment__", {
        let registry = registry.clone();
        move || -> f64 {
            let created = registry.document.borrow_mut().create_document_fragment();
            match created {
                Ok(id) => registry.handle_for(id) as f64,
                Err(_) => -1.0,
            }
        }
    });

    native!("__rust_get_element_by_id__", {
        let registry = registry.clone();
        move |id: String| -> f64 {
            let root = registry.document.borrow().root();
            let found = find_by_id(&registry.document.borrow(), root, &id);
            match found {
                Some(found_id) => registry.handle_for(found_id) as f64,
                None => -1.0,
            }
        }
    });

    native!("__rust_query_selector__", {
        let registry = registry.clone();
        move |handle: f64, selector: String| -> f64 {
            let Some(id) = registry.node_for(handle as usize) else {
                return -1.0;
            };
            let found = registry
                .document
                .borrow()
                .query_selector(id, &selector)
                .ok()
                .flatten();
            match found {
                Some(found_id) => registry.handle_for(found_id) as f64,
                None => -1.0,
            }
        }
    });

    native!("__rust_query_selector_all__", {
        let registry = registry.clone();
        move |handle: f64, selector: String| -> Vec<f64> {
            let Some(id) = registry.node_for(handle as usize) else {
                return Vec::new();
            };
            let found = registry
                .document
                .borrow()
                .query_selector_all(id, &selector)
                .unwrap_or_default();
            found
                .into_iter()
                .map(|found_id| registry.handle_for(found_id) as f64)
                .collect()
        }
    });

    native!("__rust_body__", {
        let registry = registry.clone();
        move || -> f64 {
            let root = registry.document.borrow().root();
            let existing = find_by_tag(&registry.document.borrow(), root, "body");
            if let Some(body_id) = existing {
                return registry.handle_for(body_id) as f64;
            }
            let body = registry.document.borrow_mut().create_element("body");
            match body {
                Ok(body_id) => {
                    let _ = registry.document.borrow_mut().append_child(root, body_id);
                    registry.handle_for(body_id) as f64
                }
                Err(_) => -1.0,
            }
        }
    });

    native!("__rust_head__", {
        let registry = registry.clone();
        move || -> f64 {
            let root = registry.document.borrow().root();
            let existing = find_by_tag(&registry.document.borrow(), root, "head");
            if let Some(head_id) = existing {
                return registry.handle_for(head_id) as f64;
            }
            let head = registry.document.borrow_mut().create_element("head");
            match head {
                Ok(head_id) => {
                    let _ = registry.document.borrow_mut().append_child(root, head_id);
                    registry.handle_for(head_id) as f64
                }
                Err(_) => -1.0,
            }
        }
    });

    native!("__rust_document_element__", {
        let registry = registry.clone();
        move || -> f64 {
            let existing = registry.document.borrow().document_element();
            if let Some(element_id) = existing {
                return registry.handle_for(element_id) as f64;
            }
            let root = registry.document.borrow().root();
            let html = registry.document.borrow_mut().create_element("html");
            match html {
                Ok(html_id) => {
                    let _ = registry.document.borrow_mut().append_child(root, html_id);
                    registry.handle_for(html_id) as f64
                }
                Err(_) => -1.0,
            }
        }
    });

    native!("__rust_event_path__", {
        let registry = registry.clone();
        move |handle: f64| -> Vec<f64> {
            let Some(mut id) = registry.node_for(handle as usize) else {
                return Vec::new();
            };
            let mut path = Vec::new();
            loop {
                path.push(registry.handle_for(id) as f64);
                let parent = registry.document.borrow().parent(id).ok().flatten();
                match parent {
                    Some(parent_id) => id = parent_id,
                    None => break,
                }
            }
            path.reverse();
            path
        }
    });

    native!("__rust_document_root__", {
        let registry = registry.clone();
        move || -> f64 {
            let root = registry.document.borrow().root();
            registry.handle_for(root) as f64
        }
    });

    Ok(())
}

fn node_type_of(kind: &crate::dom::node::NodeKind) -> i32 {
    use crate::dom::node::NodeKind;
    match kind {
        NodeKind::Document => 9,
        NodeKind::DocumentType(_) => 10,
        NodeKind::Element(_) => 1,
        NodeKind::Text(_) => 3,
        NodeKind::Comment(_) => 8,
        NodeKind::DocumentFragment => 11,
        NodeKind::ShadowRoot(_) => 11,
    }
}

fn is_element_with_tag(kind: &crate::dom::node::NodeKind, tag: &str) -> bool {
    matches!(kind, crate::dom::node::NodeKind::Element(element) if element.tag_name == tag)
}

fn find_by_tag(document: &Document, root: NodeId, tag: &str) -> Option<NodeId> {
    let mut stack = vec![root];
    while let Some(current) = stack.pop() {
        if let Ok(node) = document.node(current) {
            if is_element_with_tag(node.kind(), tag) {
                return Some(current);
            }
            for child in node.children().iter().rev() {
                stack.push(*child);
            }
        }
    }
    None
}

fn find_by_id(document: &Document, root: NodeId, id: &str) -> Option<NodeId> {
    let mut stack = vec![root];
    while let Some(current) = stack.pop() {
        if let Ok(node) = document.node(current) {
            if let crate::dom::node::NodeKind::Element(element) = node.kind() {
                if element.attributes.get("id") == Some(id) {
                    return Some(current);
                }
            }
            for child in node.children().iter().rev() {
                stack.push(*child);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use rquickjs::{Context, Runtime};
    use std::cell::RefCell;
    use std::rc::Rc;

    #[test]
    fn js_dom_mutations_update_rust_document() {
        let runtime = Runtime::new().expect("runtime");
        let context = Context::full(&runtime).expect("context");
        let document = Rc::new(RefCell::new(Document::new().expect("document")));
        context
            .with(|ctx| {
                install_dom_bindings(&ctx, document.clone()).expect("install");
                let result: String = ctx
                    .eval(
                        r#"
                        const div = document.createElement('div');
                        div.setAttribute('id', 'x');
                        div.textContent = 'hello';
                        document.body.appendChild(div);
                        const same = document.querySelector('#x');
                        document.getElementById('x').textContent + '|' + (same === div) + '|' + document.body.children.length;
                        "#,
                    )
                    .expect("eval");
                assert_eq!(result, "hello|true|1");
                Ok::<(), rquickjs::Error>(())
            })
            .expect("context");
    }

    #[test]
    fn js_clone_and_identity_survive() {
        let runtime = Runtime::new().expect("runtime");
        let context = Context::full(&runtime).expect("context");
        let document = Rc::new(RefCell::new(Document::new().expect("document")));
        context
            .with(|ctx| {
                install_dom_bindings(&ctx, document.clone()).expect("install");
                let result: String = ctx
                    .eval(
                        r#"
                        const div = document.createElement('div');
                        div.textContent = 'source';
                        document.body.appendChild(div);
                        const clone = div.cloneNode(true);
                        clone.textContent + '|' + (clone !== div) + '|' + (clone.parentNode === null);
                        "#,
                    )
                    .expect("eval");
                assert_eq!(result, "source|true|true");
                Ok::<(), rquickjs::Error>(())
            })
            .expect("context");
    }

    #[test]
    fn js_parsed_document_queries_attributes_and_text() {
        let runtime = Runtime::new().expect("runtime");
        let context = Context::full(&runtime).expect("context");
        context
            .with(|ctx| {
                install_dom_bindings_for_html(
                    &ctx,
                    "<html><body><div id=\"app\" class=\"a b\">hello <span>world</span></div></body></html>",
                )
                .expect("install html");
                let result: String = ctx
                    .eval(
                        r#"
                        const app = document.getElementById('app');
                        const span = document.querySelector('span');
                        const all = document.querySelectorAll('.a');
                        app.className = 'c';
                        const attrs = app.getAttribute('id') + '|' + app.hasAttribute('class') + '|' + app.className;
                        app.appendChild(document.createTextNode('!'));
                        attrs + '|' + app.textContent + '|' + (span.parentNode === app) + '|' + all.length + '|' + (app instanceof Element) + '|' + (app instanceof Node);
                        "#,
                    )
                    .expect("eval");
                assert_eq!(result, "app|true|c|hello world!|true|1|true|true");
                Ok::<(), rquickjs::Error>(())
            })
            .expect("context");
    }

    #[test]
    fn js_document_body_identity_and_child_nodes() {
        let runtime = Runtime::new().expect("runtime");
        let context = Context::full(&runtime).expect("context");
        context
            .with(|ctx| {
                install_dom_bindings_for_html(&ctx, "<html><body><div>one</div>text</body></html>")
                    .expect("install html");
                let result: String = ctx
                    .eval(
                        r#"
                        const body = document.body;
                        const same = document.querySelector('body') === body;
                        const div = body.children[0];
                        body.appendChild(document.createElement('span'));
                        (same) + '|' + body.children.length + '|' + body.childNodes.length + '|' + (div.parentNode === body);
                        "#,
                    )
                    .expect("eval");
                assert_eq!(result, "true|2|3|true");
                Ok::<(), rquickjs::Error>(())
            })
            .expect("context");
    }

    #[test]
    fn js_remove_and_fragment_insertion() {
        let runtime = Runtime::new().expect("runtime");
        let context = Context::full(&runtime).expect("context");
        context
            .with(|ctx| {
                install_dom_bindings_for_html(&ctx, "<html><body><div id=\"a\">a</div></body></html>")
                    .expect("install html");
                let result: String = ctx
                    .eval(
                        r#"
                        const body = document.body;
                        const a = document.getElementById('a');
                        a.remove();
                        const fragment = document.createDocumentFragment();
                        fragment.appendChild(document.createElement('span'));
                        fragment.appendChild(document.createElement('b'));
                        body.appendChild(fragment);
                        body.children.length + '|' + (a.parentNode === null) + '|' + (fragment.childNodes.length === 0);
                        "#,
                    )
                    .expect("eval");
                assert_eq!(result, "2|true|true");
                Ok::<(), rquickjs::Error>(())
            })
            .expect("context");
    }

    #[test]
    fn js_event_capture_target_and_bubble_order() {
        let runtime = Runtime::new().expect("runtime");
        let context = Context::full(&runtime).expect("context");
        context
            .with(|ctx| {
                install_dom_bindings_for_html(
                    &ctx,
                    "<html><body><div id=\"outer\"><button id=\"inner\">x</button></div></body></html>",
                )
                .expect("install html");
                let result: String = ctx
                    .eval(
                        r#"
                        const outer = document.getElementById('outer');
                        const inner = document.getElementById('inner');
                        const order = [];
                        outer.addEventListener('click', function (e) { order.push('outer-capture:' + e.eventPhase); }, true);
                        inner.addEventListener('click', function (e) { order.push('target:' + e.eventPhase); });
                        outer.addEventListener('click', function (e) { order.push('outer-bubble:' + e.eventPhase); });
                        document.body.addEventListener('click', function (e) { order.push('body-bubble:' + e.eventPhase); });
                        inner.dispatchEvent(new Event('click', { bubbles: true }));
                        order.join('|');
                        "#,
                    )
                    .expect("eval");
                assert_eq!(result, "outer-capture:1|target:2|outer-bubble:3|body-bubble:3");
                Ok::<(), rquickjs::Error>(())
            })
            .expect("context");
    }

    #[test]
    fn js_event_stop_propagation_prevent_default_and_once() {
        let runtime = Runtime::new().expect("runtime");
        let context = Context::full(&runtime).expect("context");
        context
            .with(|ctx| {
                install_dom_bindings_for_html(&ctx, "<html><body><div id=\"a\"><span id=\"b\"></span></div></body></html>")
                    .expect("install html");
                let result: String = ctx
                    .eval(
                        r#"
                        const a = document.getElementById('a');
                        const b = document.getElementById('b');
                        const seen = [];
                        b.addEventListener('go', function (e) {
                            seen.push('first');
                            e.stopPropagation();
                            e.preventDefault();
                        }, { once: true });
                        a.addEventListener('go', function () { seen.push('parent'); });
                        const event = new Event('go', { bubbles: true, cancelable: true });
                        const returned = b.dispatchEvent(event);
                        seen.push('default:' + event.defaultPrevented);
                        seen.push('returned:' + returned);
                        seen.push('stop:' + event._stop);
                        seen.push('parentCount:' + seen.filter(function (x) { return x === 'parent'; }).length);
                        seen.join('|');
                        "#,
                    )
                    .expect("eval");
                assert_eq!(result, "first|default:true|returned:false|stop:true|parentCount:0");
                Ok::<(), rquickjs::Error>(())
            })
            .expect("context");
    }
}
