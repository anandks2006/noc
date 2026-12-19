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

use crate::dom::{compute_style, parse_stylesheet, Document, NodeId, ShadowRootMode, Stylesheet};

type SharedDocument = Rc<RefCell<Document>>;

struct RegistryState {
    next_handle: usize,
    handle_to_node: HashMap<usize, NodeId>,
    node_to_handle: HashMap<NodeId, usize>,
}

struct HandleRegistry {
    document: SharedDocument,
    stylesheet: RefCell<Stylesheet>,
    state: RefCell<RegistryState>,
}

impl HandleRegistry {
    fn new(document: SharedDocument, css: &str) -> Self {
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
            stylesheet: RefCell::new(parse_stylesheet(css)),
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
    install_dom_bindings_with_css(ctx, document, "")
}

/// Install the Rust DOM bindings with the page stylesheet available to
/// `getComputedStyle`/`__computed_style__`.
pub fn install_dom_bindings_with_css(
    ctx: &Ctx<'_>,
    document: SharedDocument,
    css: &str,
) -> QjsResult<()> {
    let registry = Rc::new(HandleRegistry::new(document, css));
    register_native_functions(ctx, registry)?;

    ctx.eval::<(), _>(r#"
        var __node_cache__ = {};

        function Node(handle) { this.__handle__ = handle; }
        var NodeProto = Node.prototype;

        var __pending_custom_handle__ = undefined;
        function Element(handle) {
            if (handle === undefined) {
                handle = __pending_custom_handle__;
                __pending_custom_handle__ = undefined;
            }
            Node.call(this, handle);
        }
        Element.prototype = Object.create(NodeProto);
        var ElementProto = Element.prototype;
        var HTMLElement = Element;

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
        NodeProto.__setTextContent__ = function (value) {
            var type = this.nodeType;
            var isTextLike = type === 3 || type === 8;
            var text = String(value);
            if (isTextLike) {
                var oldValue = this.__textContent__();
                __rust_set_text_content__(this.__handle__, text);
                __queue_mutation__(this, { type: 'characterData', target: this, oldValue: oldValue });
            } else {
                __rust_set_text_content__(this.__handle__, text);
                __queue_mutation__(this, { type: 'childList', target: this, addedNodes: [], removedNodes: [] });
            }
        };

        NodeProto.appendChild = function (child) {
            __rust_append_child__(this.__handle__, child.__handle__);
            __queue_mutation__(this, { type: 'childList', target: this, addedNodes: [child], removedNodes: [] });
            return child;
        };
        NodeProto.removeChild = function (child) {
            __rust_remove_child__(this.__handle__, child.__handle__);
            __queue_mutation__(this, { type: 'childList', target: this, addedNodes: [], removedNodes: [child] });
            return child;
        };
        NodeProto.insertBefore = function (child, reference) {
            var ref = (reference === null || reference === undefined) ? -1 : reference.__handle__;
            __rust_insert_before__(this.__handle__, child.__handle__, ref);
            __queue_mutation__(this, { type: 'childList', target: this, addedNodes: [child], removedNodes: [] });
            return child;
        };
        NodeProto.replaceChild = function (newChild, oldChild) {
            __rust_replace_child__(this.__handle__, newChild.__handle__, oldChild.__handle__);
            __queue_mutation__(this, { type: 'childList', target: this, addedNodes: [newChild], removedNodes: [oldChild] });
            return oldChild;
        };
        NodeProto.remove = function () {
            var parent = this.parentNode;
            __rust_remove__(this.__handle__);
            if (parent) __queue_mutation__(parent, { type: 'childList', target: parent, addedNodes: [], removedNodes: [this] });
        };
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
        ElementProto.getAttribute = function (name) {
            var value = __rust_get_attribute__(this.__handle__, String(name));
            return value === undefined ? null : value;
        };
        ElementProto.setAttribute = function (name, value) {
            __rust_set_attribute__(this.__handle__, String(name), String(value));
            __queue_mutation__(this, { type: 'attributes', target: this, attributeName: String(name) });
        };
        ElementProto.hasAttribute = function (name) { return __rust_has_attribute__(this.__handle__, String(name)); };
        ElementProto.removeAttribute = function (name) {
            __rust_remove_attribute__(this.__handle__, String(name));
            __queue_mutation__(this, { type: 'attributes', target: this, attributeName: String(name) });
        };
        ElementProto.__id__ = function () { return __rust_get_attribute__(this.__handle__, 'id') || ''; };
        ElementProto.__setId__ = function (value) { this.setAttribute('id', String(value)); };
        ElementProto.__className__ = function () { return __rust_get_attribute__(this.__handle__, 'class') || ''; };
        ElementProto.__setClassName__ = function (value) { this.setAttribute('class', String(value)); };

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
        function MouseEvent(type, options) {
            options = options || {};
            Event.call(this, type, options);
            this.button = options.button || 0;
            this.buttons = options.buttons || 0;
            this.detail = options.detail || 0;
            this.clientX = options.clientX || 0;
            this.clientY = options.clientY || 0;
            this.screenX = options.screenX || 0;
            this.screenY = options.screenY || 0;
            this.ctrlKey = !!options.ctrlKey;
            this.shiftKey = !!options.shiftKey;
            this.altKey = !!options.altKey;
            this.metaKey = !!options.metaKey;
        }
        MouseEvent.prototype = Object.create(Event.prototype);
        MouseEvent.prototype.constructor = MouseEvent;
        function KeyboardEvent(type, options) {
            options = options || {};
            Event.call(this, type, options);
            this.key = options.key === undefined ? '' : String(options.key);
            this.code = options.code === undefined ? '' : String(options.code);
            this.keyCode = options.keyCode === undefined ? 0 : Number(options.keyCode);
            this.which = options.which === undefined ? this.keyCode : Number(options.which);
            this.ctrlKey = !!options.ctrlKey;
            this.shiftKey = !!options.shiftKey;
            this.altKey = !!options.altKey;
            this.metaKey = !!options.metaKey;
            this.repeat = !!options.repeat;
        }
        KeyboardEvent.prototype = Object.create(Event.prototype);
        KeyboardEvent.prototype.constructor = KeyboardEvent;
        function FocusEvent(type, options) {
            options = options || {};
            Event.call(this, type, options);
            this.relatedTarget = options.relatedTarget || null;
        }
        FocusEvent.prototype = Object.create(Event.prototype);
        FocusEvent.prototype.constructor = FocusEvent;
        function InputEvent(type, options) {
            options = options || {};
            Event.call(this, type, options);
            this.data = options.data === undefined ? null : options.data;
            this.inputType = options.inputType || '';
        }
        InputEvent.prototype = Object.create(Event.prototype);
        InputEvent.prototype.constructor = InputEvent;

        // MutationObserver. Mutation methods call __queue_mutation__; records
        // are delivered in a microtask.
        var __mutation_observers__ = [];
        function MutationObserver(callback) {
            if (!(this instanceof MutationObserver)) return new MutationObserver(callback);
            if (typeof callback !== 'function') throw new TypeError('MutationObserver callback must be a function');
            this._callback = callback;
            this._registrations = [];
            this._records = [];
            this._scheduled = false;
        }
        MutationObserver.prototype.observe = function (target, options) {
            if (!target) throw new TypeError('MutationObserver.observe target must be a Node');
            options = options || {};
            var reg = {
                target: target,
                childList: !!options.childList,
                attributes: !!options.attributes,
                characterData: !!options.characterData,
                subtree: !!options.subtree,
                attributeFilter: options.attributeFilter || null,
                attributeOldValue: !!options.attributeOldValue,
                characterDataOldValue: !!options.characterDataOldValue
            };
            for (var i = 0; i < this._registrations.length; i++) {
                if (this._registrations[i].target === target) {
                    this._registrations[i] = reg;
                    if (__mutation_observers__.indexOf(this) === -1) __mutation_observers__.push(this);
                    return;
                }
            }
            this._registrations.push(reg);
            if (__mutation_observers__.indexOf(this) === -1) __mutation_observers__.push(this);
        };
        MutationObserver.prototype.disconnect = function () {
            this._registrations = [];
            this._records = [];
            var idx = __mutation_observers__.indexOf(this);
            if (idx >= 0) __mutation_observers__.splice(idx, 1);
        };
        MutationObserver.prototype.takeRecords = function () {
            var records = this._records;
            this._records = [];
            return records;
        };
        MutationObserver.prototype._schedule = function () {
            if (this._scheduled) return;
            this._scheduled = true;
            var observer = this;
            Promise.resolve().then(function () {
                observer._scheduled = false;
                if (!observer._records.length) return;
                var records = observer._records;
                observer._records = [];
                try { observer._callback.call(observer, records, observer); } catch (e) {}
            });
        };
        function __is_descendant__(ancestor, node) {
            var current = node;
            while (current) {
                if (current === ancestor) return true;
                current = current.parentNode;
            }
            return false;
        }
        function __record_matches__(reg, record) {
            if (record.type === 'childList' && !reg.childList) return false;
            if (record.type === 'attributes' && !reg.attributes) return false;
            if (record.type === 'characterData' && !reg.characterData) return false;
            if (record.type === 'attributes' && reg.attributeFilter && reg.attributeFilter.indexOf(record.attributeName) === -1) return false;
            return true;
        }
        function __queue_mutation__(target, record) {
            for (var i = 0; i < __mutation_observers__.length; i++) {
                var observer = __mutation_observers__[i];
                var matched = false;
                for (var j = 0; j < observer._registrations.length; j++) {
                    var reg = observer._registrations[j];
                    if (reg.target === target || (reg.subtree && __is_descendant__(reg.target, target))) {
                        if (__record_matches__(reg, record)) { matched = true; break; }
                    }
                }
                if (matched) {
                    observer._records.push(record);
                    observer._schedule();
                }
            }
        }

        // Shadow DOM (basic).
        NodeProto.getRootNode = function () {
            var current = this;
            while (current.parentNode) current = current.parentNode;
            return current;
        };
        ElementProto.attachShadow = function (options) {
            var mode = (options && options.mode === 'closed') ? 'closed' : 'open';
            var handle = __rust_attach_shadow__(this.__handle__, mode);
            if (handle < 0) throw new Error('attachShadow: failed to create shadow root');
            var root = __wrap__(handle);
            this.__shadowRoot__ = root;
            this.__shadowMode__ = mode;
            return root;
        };
        Object.defineProperty(ElementProto, 'shadowRoot', {
            get: function () { return this.__shadowMode__ === 'open' ? this.__shadowRoot__ : null; }
        });

        // Custom Elements.
        var __custom_elements__ = {};
        var __custom_waiters__ = {};
        function __is_connected__(node) {
            var current = node;
            while (current) {
                if (current === document) return true;
                current = current.parentNode;
            }
            return false;
        }
        function __call_connected__(node) {
            if (!node) return;
            if (node.__upgraded__ && typeof node.connectedCallback === 'function' && !node.__connected__) {
                node.__connected__ = true;
                try { node.connectedCallback(); } catch (e) {}
            }
            var nodes = node.childNodes;
            for (var i = 0; i < nodes.length; i++) __call_connected__(nodes[i]);
        }
        function __call_disconnected__(node) {
            if (!node) return;
            if (node.__upgraded__ && typeof node.disconnectedCallback === 'function' && node.__connected__) {
                node.__connected__ = false;
                try { node.disconnectedCallback(); } catch (e) {}
            }
            var nodes = node.childNodes;
            for (var i = 0; i < nodes.length; i++) __call_disconnected__(nodes[i]);
        }
        function __upgrade_existing__(name, ctor) {
            var matches = document.querySelectorAll(name);
            for (var i = 0; i < matches.length; i++) {
                var wrapper = matches[i];
                if (wrapper.__upgraded__) continue;
                var handle = wrapper.__handle__;
                __pending_custom_handle__ = handle;
                var instance;
                try { instance = new ctor(); } catch (e) { continue; }
                if (instance.__handle__ === undefined) instance.__handle__ = handle;
                Object.setPrototypeOf(instance, ctor.prototype);
                instance.__upgraded__ = true;
                __node_cache__[handle] = instance;
                if (typeof instance.connectedCallback === 'function' && __is_connected__(instance)) {
                    instance.__connected__ = true;
                    try { instance.connectedCallback(); } catch (e) {}
                }
            }
        }
        var customElements = {
            define: function (name, ctor) {
                name = String(name);
                if (typeof ctor !== 'function') throw new TypeError('custom element constructor must be a function');
                if (name.indexOf('-') === -1) throw new Error("custom element name must contain '-'");
                if (__custom_elements__[name]) throw new Error('custom element already defined: ' + name);
                __custom_elements__[name] = ctor;
                if (__custom_waiters__[name]) {
                    __custom_waiters__[name].resolve(ctor);
                    delete __custom_waiters__[name];
                }
                __upgrade_existing__(name, ctor);
            },
            get: function (name) { return __custom_elements__[String(name)]; },
            whenDefined: function (name) {
                name = String(name);
                if (__custom_elements__[name]) return Promise.resolve(__custom_elements__[name]);
                if (!__custom_waiters__[name]) {
                    var resolve;
                    var promise = new Promise(function (r) { resolve = r; });
                    __custom_waiters__[name] = { promise: promise, resolve: resolve };
                }
                return __custom_waiters__[name].promise;
            },
            upgrade: function (root) {
                var all = (root || document).querySelectorAll('*');
                for (var i = 0; i < all.length; i++) {
                    var node = all[i];
                    var ctor = __custom_elements__[node.tagName ? node.tagName.toLowerCase() : ''];
                    if (!ctor || node.__upgraded__) continue;
                    var handle = node.__handle__;
                    __pending_custom_handle__ = handle;
                    var instance;
                    try { instance = new ctor(); } catch (e) { continue; }
                    if (instance.__handle__ === undefined) instance.__handle__ = handle;
                    Object.setPrototypeOf(instance, ctor.prototype);
                    instance.__upgraded__ = true;
                    __node_cache__[handle] = instance;
                    if (typeof instance.connectedCallback === 'function' && __is_connected__(instance)) {
                        instance.__connected__ = true;
                        try { instance.connectedCallback(); } catch (e) {}
                    }
                }
            }
        };

        // Override createElement to upgrade defined custom elements.
        DocumentProto.__createElement__ = function (tag) {
            var name = String(tag).toLowerCase();
            var handle = __rust_create_element__(name);
            var ctor = __custom_elements__[name];
            if (ctor) {
                __pending_custom_handle__ = handle;
                var instance;
                try { instance = new ctor(); } catch (e) { instance = __wrap__(handle); }
                if (instance.__handle__ === undefined) instance.__handle__ = handle;
                Object.setPrototypeOf(instance, ctor.prototype);
                instance.__upgraded__ = true;
                __node_cache__[handle] = instance;
                return instance;
            }
            return __wrap__(handle);
        };
        DocumentProto.createElement = DocumentProto.__createElement__;
        var __base_appendChild__ = NodeProto.appendChild;
        NodeProto.appendChild = function (child) {
            var result = __base_appendChild__.call(this, child);
            __call_connected__(child);
            return result;
        };
        var __base_removeChild__ = NodeProto.removeChild;
        NodeProto.removeChild = function (child) {
            __call_disconnected__(child);
            return __base_removeChild__.call(this, child);
        };
        var __base_remove__ = NodeProto.remove;
        NodeProto.remove = function () {
            __call_disconnected__(this);
            __base_remove__.call(this);
        };

        // Browser compatibility layer: properties, forms, style, selectors and
        // legacy internal names used by the shared interactive snapshot layer.
        var __active_element__ = null;
        var __form_state__ = {};
        function __state_for__(handle) {
            if (!__form_state__[handle]) __form_state__[handle] = {};
            return __form_state__[handle];
        }
        function __kebab_case__(name) {
            return String(name).replace(/([A-Z])/g, function (m) { return '-' + m.toLowerCase(); });
        }
        function __camel_case__(name) {
            return String(name).replace(/-([a-z])/g, function (m, c) { return c.toUpperCase(); });
        }
        function __parse_style_map__(text) {
            var map = {};
            var parts = String(text || '').split(';');
            for (var i = 0; i < parts.length; i++) {
                var part = parts[i].trim();
                if (!part) continue;
                var colon = part.indexOf(':');
                if (colon < 0) continue;
                var key = part.slice(0, colon).trim().toLowerCase();
                var value = part.slice(colon + 1).trim();
                if (key) map[key] = value;
            }
            return map;
        }
        function __serialize_style_map__(map) {
            var out = [];
            for (var key in map) {
                if (Object.prototype.hasOwnProperty.call(map, key) && map[key] !== '' && map[key] !== null && map[key] !== undefined) {
                    out.push(key + ': ' + map[key]);
                }
            }
            return out.join('; ');
        }
        var __style_apis__ = {};
        var __style_api_proto__ = {
            getPropertyValue: function (name) {
                var map = __parse_style_map__(this.__owner_el__.getAttribute('style') || '');
                var key = __kebab_case__(name).toLowerCase();
                return map[key] === undefined ? '' : map[key];
            },
            getPropertyPriority: function (name) {
                var value = this.getPropertyValue(name);
                return /!important\s*$/.test(value) ? 'important' : '';
            },
            setProperty: function (name, value, priority) {
                var el = this.__owner_el__;
                var key = __kebab_case__(name).toLowerCase();
                var map = __parse_style_map__(el.getAttribute('style') || '');
                if (value === null || value === undefined || value === '') {
                    delete map[key];
                } else {
                    var text = String(value);
                    if (priority === 'important' && !/!important\s*$/i.test(text)) text += ' !important';
                    map[key] = text;
                }
                el.setAttribute('style', __serialize_style_map__(map));
            },
            removeProperty: function (name) {
                var el = this.__owner_el__;
                var key = __kebab_case__(name).toLowerCase();
                var map = __parse_style_map__(el.getAttribute('style') || '');
                var old = map[key] === undefined ? '' : map[key];
                delete map[key];
                el.setAttribute('style', __serialize_style_map__(map));
                return old;
            },
            item: function (index) {
                var map = __parse_style_map__(this.__owner_el__.getAttribute('style') || '');
                var keys = Object.keys(map);
                return keys[index] || '';
            }
        };
        function __style_api__(el) {
            var key = el.__handle__;
            if (__style_apis__[key]) return __style_apis__[key];
            var api = Object.create(__style_api_proto__);
            api.__owner_el__ = el;
            Object.defineProperty(api, 'cssText', {
                get: function () { return el.getAttribute('style') || ''; },
                set: function (value) { el.setAttribute('style', String(value)); }
            });
            Object.defineProperty(api, 'length', {
                get: function () { return Object.keys(__parse_style_map__(el.getAttribute('style') || '')).length; }
            });
            __style_apis__[key] = api;
            return api;
        }
        var __STYLE_PROPS__ = ['display','visibility','color','backgroundColor','backgroundImage','width','height','minWidth','minHeight','maxWidth','maxHeight','margin','marginTop','marginRight','marginBottom','marginLeft','padding','paddingTop','paddingRight','paddingBottom','paddingLeft','border','borderWidth','borderColor','borderStyle','position','top','left','right','bottom','fontSize','fontWeight','fontFamily','fontStyle','lineHeight','textAlign','textDecoration','overflow','opacity','zIndex','flex','flexDirection','justifyContent','alignItems','gap','transform','cursor','whiteSpace','boxSizing'];
        for (var __spi__ = 0; __spi__ < __STYLE_PROPS__.length; __spi__++) {
            (function (prop) {
                Object.defineProperty(ElementProto, ['style' + prop.charAt(0).toUpperCase() + prop.slice(1)], {
                    get: function () { return this.style.getPropertyValue(__kebab_case__(prop)); },
                    set: function (value) { this.style.setProperty(__kebab_case__(prop), value); }
                });
                Object.defineProperty(__style_api_proto__, prop, {
                    get: function () { return this.getPropertyValue(__kebab_case__(prop)); },
                    set: function (value) { this.setProperty(__kebab_case__(prop), value); }
                });
            })(__STYLE_PROPS__[__spi__]);
        }
        Object.defineProperty(ElementProto, 'style', {
            get: function () { return __style_api__(this); }
        });

        function __class_list__(el) {
            function tokens() {
                var raw = el.getAttribute('class') || '';
                return raw.split(/\s+/).filter(function (part) { return part.length > 0; });
            }
            function write(items) { el.setAttribute('class', items.join(' ')); }
            var api = {
                add: function () {
                    var items = tokens();
                    for (var i = 0; i < arguments.length; i++) {
                        var token = String(arguments[i]);
                        if (token && items.indexOf(token) === -1) items.push(token);
                    }
                    write(items);
                },
                remove: function () {
                    var items = tokens();
                    for (var i = 0; i < arguments.length; i++) {
                        var token = String(arguments[i]);
                        var idx = items.indexOf(token);
                        if (idx >= 0) items.splice(idx, 1);
                    }
                    write(items);
                },
                contains: function (token) { return tokens().indexOf(String(token)) >= 0; },
                toggle: function (token, force) {
                    token = String(token);
                    var has = this.contains(token);
                    if (force === true || (force === undefined && !has)) { this.add(token); return true; }
                    if (force === false || (force === undefined && has)) { this.remove(token); return false; }
                    return has;
                },
                replace: function (oldToken, newToken) {
                    var items = tokens();
                    var idx = items.indexOf(String(oldToken));
                    if (idx < 0) return false;
                    items[idx] = String(newToken);
                    write(items);
                    return true;
                },
                item: function (index) { return tokens()[index] || null; },
                forEach: function (cb, thisArg) { tokens().forEach(function (t, i) { cb.call(thisArg, t, i, api); }); },
                toString: function () { return el.getAttribute('class') || ''; }
            };
            Object.defineProperty(api, 'length', { get: function () { return tokens().length; } });
            Object.defineProperty(api, 'value', {
                get: function () { return el.getAttribute('class') || ''; },
                set: function (v) { el.setAttribute('class', String(v)); }
            });
            var initial = tokens();
            for (var i = 0; i < initial.length; i++) {
                (function (index) {
                    Object.defineProperty(api, index, { get: function () { return tokens()[index]; }, enumerable: true });
                })(i);
            }
            if (typeof Symbol !== 'undefined' && Symbol.iterator) {
                api[Symbol.iterator] = function () { return tokens()[Symbol.iterator](); };
            }
            return api;
        }
        Object.defineProperty(ElementProto, 'classList', {
            get: function () { return __class_list__(this); }
        });

        function __dataset_proxy__(el) {
            function attrFor(prop) {
                return 'data-' + String(prop).replace(/[A-Z]/g, function (m) { return '-' + m.toLowerCase(); });
            }
            function propFor(attr) { return __camel_case__(attr.slice(5)); }
            return new Proxy({}, {
                get: function (_target, prop) {
                    if (typeof prop !== 'string') return undefined;
                    var value = el.getAttribute(attrFor(prop));
                    return value === null ? undefined : value;
                },
                set: function (_target, prop, value) {
                    el.setAttribute(attrFor(prop), String(value));
                    return true;
                },
                has: function (_target, prop) {
                    return typeof prop === 'string' && el.hasAttribute(attrFor(prop));
                },
                deleteProperty: function (_target, prop) {
                    el.removeAttribute(attrFor(prop));
                    return true;
                },
                ownKeys: function () {
                    var keys = [];
                    var names = __rust_attribute_names__(el.__handle__);
                    for (var i = 0; i < names.length; i++) {
                        if (names[i].indexOf('data-') === 0) keys.push(propFor(names[i]));
                    }
                    return keys;
                },
                getOwnPropertyDescriptor: function (_target, prop) {
                    if (typeof prop !== 'string' || !el.hasAttribute(attrFor(prop))) return undefined;
                    return { value: el.getAttribute(attrFor(prop)), writable: true, enumerable: true, configurable: true };
                }
            });
        }
        Object.defineProperty(ElementProto, 'dataset', {
            get: function () { return __dataset_proxy__(this); }
        });

        function __reflect_string__(name, attr, fallback) {
            Object.defineProperty(ElementProto, name, {
                get: function () {
                    var value = this.getAttribute(attr);
                    if (value === null) return fallback === undefined ? '' : fallback;
                    return value;
                },
                set: function (value) { this.setAttribute(attr, String(value)); },
                configurable: true
            });
        }
        function __reflect_bool__(name, attr) {
            Object.defineProperty(ElementProto, name, {
                get: function () { return this.hasAttribute(attr); },
                set: function (value) {
                    if (value) this.setAttribute(attr, '');
                    else this.removeAttribute(attr);
                },
                configurable: true
            });
        }
        function __reflect_url__(name, attr) {
            Object.defineProperty(ElementProto, name, {
                get: function () {
                    var value = this.getAttribute(attr);
                    if (value === null) return '';
                    try { return new URL(value, location.href).href; } catch (e) { return value; }
                },
                set: function (value) { this.setAttribute(attr, String(value)); },
                configurable: true
            });
        }
        __reflect_string__('title', 'title');
        __reflect_string__('lang', 'lang');
        __reflect_string__('dir', 'dir');
        __reflect_string__('role', 'role');
        __reflect_string__('name', 'name');
        __reflect_string__('placeholder', 'placeholder');
        __reflect_string__('alt', 'alt');
        __reflect_string__('rel', 'rel');
        __reflect_string__('target', 'target');
        __reflect_url__('href', 'href');
        __reflect_url__('src', 'src');
        __reflect_url__('action', 'action');
        __reflect_bool__('hidden', 'hidden');
        __reflect_bool__('disabled', 'disabled');
        __reflect_bool__('required', 'required');
        __reflect_bool__('readOnly', 'readonly');
        __reflect_bool__('multiple', 'multiple');

        function __element_tag__(el) { return String(el.tagName || '').toLowerCase(); }
        function __option_value__(opt) {
            var value = opt.getAttribute('value');
            return value === null ? String(opt.textContent || '') : value;
        }
        function __select_options__(select) {
            return select.querySelectorAll('option');
        }
        function __select_index__(select) {
            var st = __state_for__(select.__handle__);
            var opts = __select_options__(select);
            if (st.selectedIndex !== undefined) {
                if (st.selectedIndex < 0 || st.selectedIndex >= opts.length) return opts.length ? 0 : -1;
                return st.selectedIndex;
            }
            for (var i = 0; i < opts.length; i++) {
                if (opts[i].hasAttribute('selected')) return i;
            }
            return opts.length ? 0 : -1;
        }
        function __ancestor_form__(el) {
            var formId = el.getAttribute('form');
            if (formId) {
                var byId = document.getElementById(formId);
                if (byId) return byId;
            }
            var p = el.parentNode;
            while (p) {
                if (p.nodeType === 1 && __element_tag__(p) === 'form') return p;
                p = p.parentNode;
            }
            return null;
        }
        function __controls_in__(root) {
            var out = [];
            var all = root.querySelectorAll('input, select, textarea, button');
            for (var i = 0; i < all.length; i++) out.push(all[i]);
            return out;
        }

        Object.defineProperty(ElementProto, 'type', {
            get: function () {
                var tag = __element_tag__(this);
                var value = this.getAttribute('type');
                if (tag === 'input') return (value === null || value === '') ? 'text' : value.toLowerCase();
                if (tag === 'button') return (value === null || value === '') ? 'submit' : value.toLowerCase();
                return value === null ? '' : value;
            },
            set: function (value) { this.setAttribute('type', String(value)); },
            configurable: true
        });
        Object.defineProperty(ElementProto, 'value', {
            get: function () {
                var tag = __element_tag__(this);
                var st = __state_for__(this.__handle__);
                if (tag === 'select') {
                    var idx = __select_index__(this);
                    if (idx < 0) return '';
                    var opts = __select_options__(this);
                    return __option_value__(opts[idx]);
                }
                if (tag === 'option') return __option_value__(this);
                if (tag === 'textarea') {
                    if (st.valueDirty) return st.value;
                    return String(this.textContent || '');
                }
                if (tag === 'input' || tag === 'button') {
                    if (st.valueDirty) return st.value;
                    var attr = this.getAttribute('value');
                    return attr === null ? '' : attr;
                }
                return this.getAttribute('value') || '';
            },
            set: function (value) {
                var tag = __element_tag__(this);
                var text = String(value);
                var st = __state_for__(this.__handle__);
                if (tag === 'select') {
                    var opts = __select_options__(this);
                    var selected = -1;
                    for (var i = 0; i < opts.length; i++) {
                        if (__option_value__(opts[i]) === text) { selected = i; break; }
                    }
                    st.selectedIndex = selected;
                    return;
                }
                if (tag === 'option') { this.setAttribute('value', text); return; }
                st.value = text;
                st.valueDirty = true;
            },
            configurable: true
        });
        Object.defineProperty(ElementProto, 'defaultValue', {
            get: function () {
                if (__element_tag__(this) === 'textarea') return String(this.textContent || '');
                var attr = this.getAttribute('value');
                return attr === null ? '' : attr;
            },
            set: function (value) {
                if (__element_tag__(this) === 'textarea') this.textContent = String(value);
                else this.setAttribute('value', String(value));
            },
            configurable: true
        });
        Object.defineProperty(ElementProto, 'checked', {
            get: function () {
                var st = __state_for__(this.__handle__);
                if (st.checkedDirty) return st.checked;
                return this.hasAttribute('checked');
            },
            set: function (value) {
                var st = __state_for__(this.__handle__);
                st.checked = !!value;
                st.checkedDirty = true;
            },
            configurable: true
        });
        Object.defineProperty(ElementProto, 'defaultChecked', {
            get: function () { return this.hasAttribute('checked'); },
            set: function (value) {
                if (value) this.setAttribute('checked', '');
                else this.removeAttribute('checked');
            },
            configurable: true
        });
        Object.defineProperty(ElementProto, 'selected', {
            get: function () {
                var parent = this.parentNode;
                while (parent && (parent.nodeType !== 1 || __element_tag__(parent) !== 'select')) parent = parent.parentNode;
                if (!parent) return this.hasAttribute('selected');
                var opts = __select_options__(parent);
                return __select_index__(parent) === opts.indexOf(this);
            },
            set: function (value) {
                var parent = this.parentNode;
                while (parent && (parent.nodeType !== 1 || __element_tag__(parent) !== 'select')) parent = parent.parentNode;
                if (!parent) return;
                var opts = __select_options__(parent);
                var idx = opts.indexOf(this);
                if (idx < 0) return;
                var st = __state_for__(parent.__handle__);
                if (value) {
                    st.selectedIndex = idx;
                } else if (__select_index__(parent) === idx) {
                    st.selectedIndex = idx > 0 ? idx - 1 : (opts.length > 1 ? 1 : -1);
                }
            },
            configurable: true
        });
        Object.defineProperty(ElementProto, 'selectedIndex', {
            get: function () { return __element_tag__(this) === 'select' ? __select_index__(this) : -1; },
            set: function (value) {
                if (__element_tag__(this) !== 'select') return;
                var idx = Number(value) | 0;
                var opts = __select_options__(this);
                if (idx < 0 || idx >= opts.length) idx = -1;
                __state_for__(this.__handle__).selectedIndex = idx;
            },
            configurable: true
        });
        Object.defineProperty(ElementProto, 'options', {
            get: function () {
                if (__element_tag__(this) !== 'select') return [];
                var opts = __select_options__(this);
                var list = opts.slice();
                list.item = function (i) { return this[i] || null; };
                return list;
            },
            configurable: true
        });
        Object.defineProperty(ElementProto, 'text', {
            get: function () { return String(this.textContent || ''); },
            set: function (value) { this.textContent = String(value); },
            configurable: true
        });
        Object.defineProperty(ElementProto, 'label', {
            get: function () {
                var attr = this.getAttribute('label');
                return attr === null ? String(this.textContent || '').trim() : attr;
            },
            set: function (value) { this.setAttribute('label', String(value)); },
            configurable: true
        });
        Object.defineProperty(ElementProto, 'form', {
            get: function () {
                var tag = __element_tag__(this);
                if (tag === 'form') return this;
                if (tag === 'input' || tag === 'select' || tag === 'textarea' || tag === 'button' || tag === 'fieldset' || tag === 'output') {
                    return __ancestor_form__(this);
                }
                return null;
            },
            configurable: true
        });
        Object.defineProperty(ElementProto, 'elements', {
            get: function () {
                if (__element_tag__(this) !== 'form') return [];
                var list = __controls_in__(this);
                list.item = function (i) { return this[i] || null; };
                return list;
            },
            configurable: true
        });
        Object.defineProperty(ElementProto, 'isContentEditable', {
            get: function () {
                var current = this;
                while (current && current.nodeType === 1) {
                    var attr = current.getAttribute('contenteditable');
                    if (attr !== null) return attr === '' || attr.toLowerCase() === 'true' || attr.toLowerCase() === 'plaintext-only';
                    current = current.parentNode;
                }
                return false;
            },
            configurable: true
        });

        Object.defineProperty(ElementProto, 'innerHTML', {
            get: function () { return __rust_get_inner_html__(this.__handle__); },
            set: function (value) {
                if (__rust_set_inner_html__(this.__handle__, String(value))) {
                    __queue_mutation__(this, { type: 'childList', target: this, addedNodes: [], removedNodes: [] });
                }
            },
            configurable: true
        });
        Object.defineProperty(ElementProto, 'outerHTML', {
            get: function () { return __rust_get_outer_html__(this.__handle__); },
            configurable: true
        });
        Object.defineProperty(NodeProto, 'innerText', {
            get: function () { return this.textContent || ''; },
            set: function (value) { this.textContent = String(value); },
            configurable: true
        });
        Object.defineProperty(NodeProto, 'nodeValue', {
            get: function () {
                var type = this.nodeType;
                return (type === 3 || type === 8) ? this.textContent : null;
            },
            set: function (value) {
                if (this.nodeType === 3 || this.nodeType === 8) this.textContent = String(value);
            },
            configurable: true
        });
        Object.defineProperty(NodeProto, 'data', {
            get: function () { return this.textContent || ''; },
            set: function (value) { this.textContent = String(value); },
            configurable: true
        });
        Object.defineProperty(NodeProto, 'parentElement', {
            get: function () { var p = this.parentNode; return p && p.nodeType === 1 ? p : null; },
            configurable: true
        });
        Object.defineProperty(ElementProto, '_tag', {
            get: function () { return __element_tag__(this); },
            configurable: true
        });
        Object.defineProperty(NodeProto, '_parent', {
            get: function () { return this.parentNode; },
            configurable: true
        });
        Object.defineProperty(NodeProto, '_children', {
            get: function () { return this.childNodes; },
            configurable: true
        });
        Object.defineProperty(NodeProto, '_text', {
            get: function () {
                var type = this.nodeType;
                return (type === 3 || type === 8) ? this.textContent : undefined;
            },
            configurable: true
        });

        NodeProto.focus = function () { __active_element__ = this; };
        NodeProto.blur = function () { if (__active_element__ === this) __active_element__ = null; };
        ElementProto.click = function () {
            this.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true, button: 0 }));
        };
        ElementProto.matches = function (selector) {
            var root = this.getRootNode ? this.getRootNode() : document;
            var matches = root.querySelectorAll(String(selector));
            for (var i = 0; i < matches.length; i++) if (matches[i] === this) return true;
            return false;
        };
        ElementProto.closest = function (selector) {
            var current = this;
            while (current && current.nodeType === 1) {
                if (current.matches(selector)) return current;
                current = current.parentNode;
            }
            return null;
        };
        Object.defineProperty(DocumentProto, 'activeElement', {
            get: function () { return __active_element__ || this.body || null; },
            configurable: true
        });
        DocumentProto.createEvent = function (type) {
            if (type === 'MouseEvents' || type === 'MouseEvent') return new MouseEvent('');
            if (type === 'KeyboardEvent') return new KeyboardEvent('');
            if (type === 'CustomEvent') return new CustomEvent('');
            return new Event('');
        };
        function __define_handler_property__(name, type) {
            Object.defineProperty(ElementProto, name, {
                get: function () { return this['__handler_' + type + '__'] || null; },
                set: function (fn) {
                    var old = this['__handler_' + type + '__'];
                    if (old) this.removeEventListener(type, old);
                    this['__handler_' + type + '__'] = (typeof fn === 'function') ? fn : null;
                    if (this['__handler_' + type + '__']) this.addEventListener(type, fn);
                },
                configurable: true
            });
        }
        __define_handler_property__('onclick', 'click');
        __define_handler_property__('ondblclick', 'dblclick');
        __define_handler_property__('oninput', 'input');
        __define_handler_property__('onchange', 'change');
        __define_handler_property__('onsubmit', 'submit');
        __define_handler_property__('onkeydown', 'keydown');
        __define_handler_property__('onkeyup', 'keyup');
        __define_handler_property__('onfocus', 'focus');
        __define_handler_property__('onblur', 'blur');
        __define_handler_property__('onload', 'load');

        try {
            Object.defineProperty(globalThis, '__dom_version__', {
                get: function () { return __rust_document_revision__(); },
                configurable: true
            });
        } catch (e) {}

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

    native!("__rust_attribute_names__", {
        let registry = registry.clone();
        move |handle: f64| -> Vec<String> {
            let Some(id) = registry.node_for(handle as usize) else {
                return Vec::new();
            };
            registry
                .document
                .borrow()
                .attribute_names(id)
                .unwrap_or_default()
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

    native!("__rust_attach_shadow__", {
        let registry = registry.clone();
        move |handle: f64, mode: String| -> f64 {
            let Some(host) = registry.node_for(handle as usize) else {
                return -1.0;
            };
            let mode = if mode == "closed" {
                ShadowRootMode::Closed
            } else {
                ShadowRootMode::Open
            };
            let created = registry.document.borrow_mut().create_shadow_root(host, mode);
            match created {
                Ok(root_id) => registry.handle_for(root_id) as f64,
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

    native!("__rust_document_revision__", {
        let registry = registry.clone();
        move || -> f64 { registry.document.borrow().revision() as f64 }
    });

    native!("__rust_set_stylesheet__", {
        let registry = registry.clone();
        move |css: String| {
            *registry.stylesheet.borrow_mut() = parse_stylesheet(&css);
        }
    });

    native!("__rust_computed_style_json__", {
        let registry = registry.clone();
        move |handle: f64| -> String {
            let Some(id) = registry.node_for(handle as usize) else {
                return "{}".to_string();
            };
            let document = registry.document.borrow();
            let stylesheet = registry.stylesheet.borrow();
            let style = compute_style(&document, &stylesheet, id, (1200, 800));
            serde_json::to_string(style.properties()).unwrap_or_else(|_| "{}".to_string())
        }
    });

    native!("__rust_get_inner_html__", {
        let registry = registry.clone();
        move |handle: f64| -> String {
            let Some(id) = registry.node_for(handle as usize) else {
                return String::new();
            };
            let document = registry.document.borrow();
            serialize_children(&document, id)
        }
    });

    native!("__rust_get_outer_html__", {
        let registry = registry.clone();
        move |handle: f64| -> String {
            let Some(id) = registry.node_for(handle as usize) else {
                return String::new();
            };
            let document = registry.document.borrow();
            let mut out = String::new();
            serialize_node(&document, id, &mut out);
            out
        }
    });

    native!("__rust_set_inner_html__", {
        let registry = registry.clone();
        move |handle: f64, html: String| -> bool {
            let Some(id) = registry.node_for(handle as usize) else {
                return false;
            };
            let wrapper = format!("<!doctype html><html><body>{html}</body></html>");
            let Ok(parsed) = crate::dom::parse_html(&wrapper) else {
                return false;
            };
            let parsed_body = parsed
                .query_selector(parsed.root(), "body")
                .ok()
                .flatten()
                .unwrap_or(parsed.root());
            let imported: Vec<NodeId> = parsed
                .children(parsed_body)
                .map(|children| children.to_vec())
                .unwrap_or_default()
                .into_iter()
                .filter_map(|child| {
                    registry
                        .document
                        .borrow_mut()
                        .import_node(&parsed, child, true)
                        .ok()
                })
                .collect();
            let mut document = registry.document.borrow_mut();
            if document.set_text_content(id, "").is_err() {
                return false;
            }
            for child in imported {
                let _ = document.append_child(id, child);
            }
            true
        }
    });

    Ok(())
}

fn escape_html_text(text: &str, out: &mut String) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
}

fn escape_html_attr(text: &str, out: &mut String) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
}

fn serialize_children(document: &Document, id: NodeId) -> String {
    let mut out = String::new();
    if let Ok(children) = document.children(id) {
        for child in children {
            serialize_node(document, *child, &mut out);
        }
    }
    out
}

fn serialize_node(document: &Document, id: NodeId, out: &mut String) {
    use crate::dom::node::NodeKind;
    let Ok(node) = document.node(id) else {
        return;
    };
    match node.kind() {
        NodeKind::Element(element) => {
            out.push('<');
            out.push_str(&element.tag_name);
            for attribute in element.attributes.iter() {
                out.push(' ');
                out.push_str(&attribute.name);
                out.push_str("=\"");
                escape_html_attr(&attribute.value, out);
                out.push('"');
            }
            out.push('>');
            let void = matches!(
                element.tag_name.as_str(),
                "area" | "base" | "br" | "col" | "embed" | "hr" | "img" | "input" | "link"
                    | "meta" | "param" | "source" | "track" | "wbr"
            );
            if !void {
                out.push_str(&serialize_children(document, id));
                out.push_str("</");
                out.push_str(&element.tag_name);
                out.push('>');
            }
        }
        NodeKind::Text(text) => escape_html_text(text, out),
        NodeKind::Comment(text) => {
            out.push_str("<!--");
            out.push_str(text);
            out.push_str("-->");
        }
        NodeKind::DocumentType(data) => {
            out.push_str("<!DOCTYPE ");
            out.push_str(&data.name);
            out.push('>');
        }
        NodeKind::Document | NodeKind::DocumentFragment | NodeKind::ShadowRoot(_) => {
            out.push_str(&serialize_children(document, id));
        }
    }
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

    #[test]
    fn js_mutation_observer_delivers_childlist_and_attribute_records() {
        let runtime = Runtime::new().expect("runtime");
        let context = Context::full(&runtime).expect("context");
        context
            .with(|ctx| {
                install_dom_bindings_for_html(&ctx, "<html><body><div id=\"app\"></div></body></html>")
                    .expect("install html");
                ctx.eval::<(), _>(
                    r#"
                    var __records__ = [];
                    var __observer__ = new MutationObserver(function (records) { __records__ = records; });
                    var __app__ = document.getElementById('app');
                    __observer__.observe(__app__, { childList: true, attributes: true, subtree: true });
                    var __child__ = document.createElement('span');
                    __app__.appendChild(__child__);
                    __app__.setAttribute('class', 'changed');
                    "#,
                )
                .expect("setup");
                ctx.drain_jobs().expect("drain jobs");
                let result: String = ctx
                    .eval(
                        r#"
                        __records__.length + '|' + __records__[0].type + '|' + (__records__[0].addedNodes[0] === __child__) + '|' + __records__[1].type + '|' + __records__[1].attributeName;
                        "#,
                    )
                    .expect("eval");
                assert_eq!(result, "2|childList|true|attributes|class");
                Ok::<(), rquickjs::Error>(())
            })
            .expect("context");
    }

    #[test]
    fn js_mutation_observer_subtree_and_take_records() {
        let runtime = Runtime::new().expect("runtime");
        let context = Context::full(&runtime).expect("context");
        context
            .with(|ctx| {
                install_dom_bindings_for_html(&ctx, "<html><body><div id=\"app\"><span id=\"child\"></span></div></body></html>")
                    .expect("install html");
                let result: String = ctx
                    .eval(
                        r#"
                        var __records__ = [];
                        var __observer__ = new MutationObserver(function (records) { __records__ = records; });
                        var __app__ = document.getElementById('app');
                        var __child__ = document.getElementById('child');
                        __observer__.observe(__app__, { attributes: true, subtree: true });
                        __child__.setAttribute('data-x', '1');
                        var taken = __observer__.takeRecords();
                        __observer__.disconnect();
                        taken.length + '|' + taken[0].type + '|' + taken[0].target.__handle__;
                        "#,
                    )
                    .expect("eval");
                let prefix = result.split('|').take(2).collect::<Vec<_>>().join("|");
                assert_eq!(prefix, "1|attributes");
                Ok::<(), rquickjs::Error>(())
            })
            .expect("context");
    }

    #[test]
    fn js_shadow_root_basics() {
        let runtime = Runtime::new().expect("runtime");
        let context = Context::full(&runtime).expect("context");
        context
            .with(|ctx| {
                install_dom_bindings_for_html(&ctx, "<html><body></body></html>").expect("install html");
                let result: String = ctx
                    .eval(
                        r#"
                        const host = document.createElement('div');
                        document.body.appendChild(host);
                        const root = host.attachShadow({ mode: 'open' });
                        const span = document.createElement('span');
                        root.appendChild(span);
                        (host.shadowRoot === root) + '|' + (root.nodeType === 11) + '|' + (host.getRootNode() === document) + '|' + (span.parentNode === root) + '|' + (host.textContent === '');
                        "#,
                    )
                    .expect("eval");
                assert_eq!(result, "true|true|true|true|true");
                Ok::<(), rquickjs::Error>(())
            })
            .expect("context");
    }

    #[test]
    fn js_custom_elements_lifecycle() {
        let runtime = Runtime::new().expect("runtime");
        let context = Context::full(&runtime).expect("context");
        context
            .with(|ctx| {
                install_dom_bindings_for_html(&ctx, "<html><body></body></html>").expect("install html");
                let result: String = ctx
                    .eval(
                        r#"
                        class MyThing extends HTMLElement {
                            constructor() { super(); this.__constructed__ = true; }
                            connectedCallback() { this.__connected__ = true; }
                            disconnectedCallback() { this.__disconnected__ = true; }
                        }
                        customElements.define('my-thing', MyThing);
                        const el = document.createElement('my-thing');
                        document.body.appendChild(el);
                        const constructed = el.__constructed__ === true;
                        const connected = el.__connected__ === true;
                        const instance = (el instanceof MyThing) && (el instanceof HTMLElement);
                        el.remove();
                        constructed + '|' + connected + '|' + instance + '|' + (el.__disconnected__ === true) + '|' + (customElements.get('my-thing') === MyThing);
                        "#,
                    )
                    .expect("eval");
                assert_eq!(result, "true|true|true|true|true");
                Ok::<(), rquickjs::Error>(())
            })
            .expect("context");
    }
}

#[cfg(test)]
mod compat_tests {
    use super::*;
    use rquickjs::{Context, Runtime};

    #[test]
    fn js_inner_text_html_style_class_dataset_and_form_compat() {
        let runtime = Runtime::new().expect("runtime");
        let context = Context::full(&runtime).expect("context");
        context
            .with(|ctx| {
                install_dom_bindings_for_html(
                    &ctx,
                    "<html><body><div id=\"out\" class=\"a b\"></div><select name=\"choice\"><option value=\"a\" selected>A</option><option value=\"b\">B</option></select><input id=\"q\" value=\"hello\"></body></html>",
                )
                .expect("install");
                let value: String = ctx
                    .eval(
                        r#"
                        var out = document.getElementById('out');
                        out.innerText = 'ready';
                        out.classList.add('c');
                        out.dataset.userId = '42';
                        out.style.setProperty('display', 'none');
                        var s = document.querySelector('select');
                        var opts = s.querySelectorAll('option');
                        var firstOption = opts[0].getAttribute('value') + ':' + opts[0].hasAttribute('selected');
                        s.selectedIndex = 1;
                        var q = document.getElementById('q');
                        q.value = 'changed';
                        out.innerHTML = '<b>bold</b><i>it</i>';
                        [
                            out._tag,
                            out._parent === document.body,
                            out._children.length,
                            out.innerHTML,
                            out.outerHTML,
                            out.classList.contains('c'),
                            out.dataset.userId,
                            out.getAttribute('style'),
                            firstOption,
                            s.selectedIndex,
                            s.value,
                            s.options[1].value,
                            q.value,
                            q.defaultValue
                        ].join('|');
                        "#,
                    )
                    .expect("eval");
                assert_eq!(
                    value,
                    "div|true|2|<b>bold</b><i>it</i>|<div id=\"out\" class=\"a b c\" data-user-id=\"42\" style=\"display: none\"><b>bold</b><i>it</i></div>|true|42|display: none|a:true|1|b|b|changed|hello"
                );
                Ok::<(), rquickjs::Error>(())
            })
            .expect("context");
    }

    #[test]
    fn js_interactive_compat_layer_handles_events_forms_and_dom() {
        let runtime = Runtime::new().expect("runtime");
        let context = Context::full(&runtime).expect("context");
        context
            .with(|ctx| {
                install_dom_bindings_for_html(
                    &ctx,
                    "<html><body><input id=\"t\"><div id=\"out\"></div><script></script></body></html>",
                )
                .expect("install");
                let value: String = ctx
                    .eval(
                        r#"
                        var t = document.getElementById('t');
                        var out = document.getElementById('out');
                        t.addEventListener('keydown', function (e) {
                            out.innerText = 'key=' + e.key + ' value=' + e.target.value;
                        });
                        t.value = 'hello';
                        t.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', keyCode: 13 }));
                        (out.textContent === 'key=Enter value=hello') + '|' + (t.form === null);
                        "#,
                    )
                    .expect("eval");
                assert_eq!(value, "true|true");
                Ok::<(), rquickjs::Error>(())
            })
            .expect("context");
    }
}
