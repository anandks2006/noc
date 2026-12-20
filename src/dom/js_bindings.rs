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

use crate::dom::{compute_styles, parse_stylesheet, Document, NodeId, ShadowRootMode, Stylesheet};

type SharedDocument = Rc<RefCell<Document>>;

static UPLOAD_COMMAND_ACTIVE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Enable privileged file/download bridges only while a user command is being
/// evaluated. Page scripts cannot invoke them outside that window.
pub(crate) fn set_upload_command_active(active: bool) {
    UPLOAD_COMMAND_ACTIVE.store(active, std::sync::atomic::Ordering::SeqCst);
}

fn upload_command_active() -> bool {
    UPLOAD_COMMAND_ACTIVE.load(std::sync::atomic::Ordering::SeqCst)
}

fn base64_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let value = ((chunk[0] as u32) << 16)
            | ((chunk.get(1).copied().unwrap_or(0) as u32) << 8)
            | chunk.get(2).copied().unwrap_or(0) as u32;
        out.push(ALPHABET[((value >> 18) & 63) as usize] as char);
        out.push(ALPHABET[((value >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[((value >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[(value & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn guess_upload_type(name: &str) -> &'static str {
    let extension = name
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase())
        .unwrap_or_default();
    match extension.as_str() {
        "txt" | "md" | "csv" | "json" => "text/plain",
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "js" => "text/javascript",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    }
}

struct RegistryState {
    next_handle: usize,
    handle_to_node: HashMap<usize, NodeId>,
    node_to_handle: HashMap<NodeId, usize>,
}

#[derive(Default)]
struct ComputedStyleCache {
    revision: (u64, u64),
    styles: HashMap<usize, String>,
}

struct HandleRegistry {
    document: SharedDocument,
    stylesheet: RefCell<Stylesheet>,
    computed_styles: RefCell<ComputedStyleCache>,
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
            computed_styles: RefCell::new(ComputedStyleCache::default()),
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

        function EventTarget() {}
        var EventTargetProto = EventTarget.prototype;
        EventTargetProto.addEventListener = function (type, fn, options) {
            if (!fn) return;
            type = String(type);
            if (!Object.prototype.hasOwnProperty.call(this, '__target_listeners__')) {
                Object.defineProperty(this, '__target_listeners__', { value: {}, writable: true });
            }
            var map = this.__target_listeners__;
            if (!map[type]) map[type] = [];
            var list = map[type];
            var capture = options === true || !!(options && options.capture);
            for (var i = 0; i < list.length; i++) {
                if (list[i].fn === fn && list[i].capture === capture) return;
            }
            list.push({ fn: fn, capture: capture, once: !!(options && options.once) });
        };
        EventTargetProto.removeEventListener = function (type, fn, options) {
            type = String(type);
            var map = this.__target_listeners__ || {};
            var list = map[type] || [];
            var capture = options === true || !!(options && options.capture);
            for (var i = list.length - 1; i >= 0; i--) {
                if (list[i].fn === fn && list[i].capture === capture) list.splice(i, 1);
            }
        };
        EventTargetProto.dispatchEvent = function (event) {
            if (!event || !event.type) return true;
            var map = this.__target_listeners__ || {};
            var list = (map[event.type] || []).slice();
            event.target = this;
            event.currentTarget = this;
            event.eventPhase = 2;
            event._stop = false;
            event._stopImmediate = false;
            for (var i = 0; i < list.length; i++) {
                var entry = list[i];
                if (entry.once) {
                    var current = map[event.type] || [];
                    var index = current.indexOf(entry);
                    if (index >= 0) current.splice(index, 1);
                }
                try {
                    if (typeof entry.fn === 'function') entry.fn.call(this, event);
                    else if (entry.fn && typeof entry.fn.handleEvent === 'function') entry.fn.handleEvent(event);
                } catch (e) {
                    if (typeof console !== 'undefined' && console.error) console.error(e);
                }
                if (event._stopImmediate) break;
            }
            event.currentTarget = null;
            event.eventPhase = 0;
            return !event.defaultPrevented;
        };

        function Node(handle) { this.__handle__ = handle; }
        Node.prototype = Object.create(EventTargetProto);
        Node.prototype.constructor = Node;
        var NodeProto = Node.prototype;

        var __pending_custom_handle__ = undefined;
        function Element(handle) { Node.call(this, handle); }
        Element.prototype = Object.create(NodeProto);
        Element.prototype.constructor = Element;

        function HTMLElement(handle) {
            if (handle === undefined) {
                handle = __pending_custom_handle__;
                __pending_custom_handle__ = undefined;
            }
            Element.call(this, handle);
        }
        HTMLElement.prototype = Object.create(Element.prototype);
        HTMLElement.prototype.constructor = HTMLElement;
        var ElementProto = HTMLElement.prototype;

        function Document(handle) { Node.call(this, handle); }
        Document.prototype = Object.create(NodeProto);
        Document.prototype.constructor = Document;
        function HTMLDocument(handle) { Document.call(this, handle); }
        HTMLDocument.prototype = Object.create(Document.prototype);
        HTMLDocument.prototype.constructor = HTMLDocument;
        var DocumentProto = HTMLDocument.prototype;

        function Text() {}
        Text.prototype = Object.create(NodeProto);
        Text.prototype.constructor = Text;
        function Comment() {}
        Comment.prototype = Object.create(NodeProto);
        Comment.prototype.constructor = Comment;
        function DocumentFragment() {}
        DocumentFragment.prototype = Object.create(NodeProto);
        DocumentFragment.prototype.constructor = DocumentFragment;
        function ShadowRoot() {}
        ShadowRoot.prototype = Object.create(DocumentFragment.prototype);
        ShadowRoot.prototype.constructor = ShadowRoot;
        function Window() {}
        Window.prototype = Object.create(EventTargetProto);
        Window.prototype.constructor = Window;
        globalThis.EventTarget = EventTarget;
        globalThis.Node = Node;
        globalThis.Element = Element;
        globalThis.HTMLElement = HTMLElement;
        globalThis.Document = Document;
        globalThis.HTMLDocument = HTMLDocument;
        globalThis.Text = Text;
        globalThis.Comment = Comment;
        globalThis.DocumentFragment = DocumentFragment;
        globalThis.ShadowRoot = ShadowRoot;
        globalThis.Window = Window;

        function __make_interface__(name, parent) {
            var ctor = function (handle) { if (parent) parent.call(this, handle); };
            ctor.prototype = Object.create((parent || HTMLElement).prototype);
            ctor.prototype.constructor = ctor;
            globalThis[name] = ctor;
            return ctor;
        }
        var HTMLUnknownElement = __make_interface__('HTMLUnknownElement');
        var HTMLDivElement = __make_interface__('HTMLDivElement');
        var HTMLSpanElement = __make_interface__('HTMLSpanElement');
        var HTMLInputElement = __make_interface__('HTMLInputElement');
        var HTMLIFrameElement = __make_interface__('HTMLIFrameElement');
        var HTMLAnchorElement = __make_interface__('HTMLAnchorElement');
        var HTMLButtonElement = __make_interface__('HTMLButtonElement');
        var HTMLFormElement = __make_interface__('HTMLFormElement');
        var HTMLSelectElement = __make_interface__('HTMLSelectElement');
        var HTMLTextAreaElement = __make_interface__('HTMLTextAreaElement');
        var HTMLImageElement = __make_interface__('HTMLImageElement');
        var HTMLCanvasElement = __make_interface__('HTMLCanvasElement');
        var HTMLMediaElement = __make_interface__('HTMLMediaElement');
        var HTMLVideoElement = __make_interface__('HTMLVideoElement', HTMLMediaElement);
        var HTMLAudioElement = __make_interface__('HTMLAudioElement', HTMLMediaElement);
        var HTMLSlotElement = __make_interface__('HTMLSlotElement');
        var HTMLDialogElement = __make_interface__('HTMLDialogElement');
        var HTMLBodyElement = __make_interface__('HTMLBodyElement');
        var HTMLHeadElement = __make_interface__('HTMLHeadElement');
        var HTMLHtmlElement = __make_interface__('HTMLHtmlElement');
        var HTMLTitleElement = __make_interface__('HTMLTitleElement');
        var HTMLMetaElement = __make_interface__('HTMLMetaElement');
        var HTMLLinkElement = __make_interface__('HTMLLinkElement');
        var HTMLScriptElement = __make_interface__('HTMLScriptElement');
        var HTMLStyleElement = __make_interface__('HTMLStyleElement');
        var HTMLParagraphElement = __make_interface__('HTMLParagraphElement');
        var HTMLHeadingElement = __make_interface__('HTMLHeadingElement');
        var HTMLUListElement = __make_interface__('HTMLUListElement');
        var HTMLOListElement = __make_interface__('HTMLOListElement');
        var HTMLOptionElement = __make_interface__('HTMLOptionElement');
        var HTMLLIElement = __make_interface__('HTMLLIElement');
        var HTMLLabelElement = __make_interface__('HTMLLabelElement');
        var HTMLBRElement = __make_interface__('HTMLBRElement');
        var HTMLHRElement = __make_interface__('HTMLHRElement');
        var HTMLPreElement = __make_interface__('HTMLPreElement');
        var HTMLTableElement = __make_interface__('HTMLTableElement');
        var HTMLTableRowElement = __make_interface__('HTMLTableRowElement');
        var HTMLTableCellElement = __make_interface__('HTMLTableCellElement');
        var HTMLTableSectionElement = __make_interface__('HTMLTableSectionElement');
        var HTMLSourceElement = __make_interface__('HTMLSourceElement');
        var HTMLBaseElement = __make_interface__('HTMLBaseElement');
        var HTMLTemplateElement = __make_interface__('HTMLTemplateElement');
        var HTMLFieldSetElement = __make_interface__('HTMLFieldSetElement');
        var HTMLLegendElement = __make_interface__('HTMLLegendElement');
        var HTMLDListElement = __make_interface__('HTMLDListElement');
        var HTMLQuoteElement = __make_interface__('HTMLQuoteElement');
        var SVGElement = __make_interface__('SVGElement', Element);
        var __HTML_INTERFACE_BY_TAG__ = {
            div: HTMLDivElement, span: HTMLSpanElement, input: HTMLInputElement,
            iframe: HTMLIFrameElement, a: HTMLAnchorElement, button: HTMLButtonElement,
            form: HTMLFormElement, select: HTMLSelectElement, textarea: HTMLTextAreaElement,
            img: HTMLImageElement, canvas: HTMLCanvasElement, video: HTMLVideoElement,
            audio: HTMLAudioElement, body: HTMLBodyElement, head: HTMLHeadElement,
            html: HTMLHtmlElement, title: HTMLTitleElement, meta: HTMLMetaElement,
            link: HTMLLinkElement, script: HTMLScriptElement, style: HTMLStyleElement,
            p: HTMLParagraphElement, h1: HTMLHeadingElement, h2: HTMLHeadingElement,
            h3: HTMLHeadingElement, h4: HTMLHeadingElement, h5: HTMLHeadingElement,
            h6: HTMLHeadingElement, ul: HTMLUListElement, ol: HTMLOListElement,
            option: HTMLOptionElement, li: HTMLLIElement, label: HTMLLabelElement,
            br: HTMLBRElement, hr: HTMLHRElement, pre: HTMLPreElement,
            table: HTMLTableElement, tr: HTMLTableRowElement, td: HTMLTableCellElement,
            th: HTMLTableCellElement, thead: HTMLTableSectionElement,
            tbody: HTMLTableSectionElement, tfoot: HTMLTableSectionElement,
            source: HTMLSourceElement, base: HTMLBaseElement, template: HTMLTemplateElement,
            fieldset: HTMLFieldSetElement, legend: HTMLLegendElement, dl: HTMLDListElement,
            blockquote: HTMLQuoteElement, q: HTMLQuoteElement, slot: HTMLSlotElement,
            dialog: HTMLDialogElement
        };

        function __wrap__(handle) {
            if (__node_cache__[handle] !== undefined) return __node_cache__[handle];
            var nodeType = __rust_node_type__(handle);
            var proto = NodeProto;
            if (nodeType === 1) {
                var tag = __rust_node_name__(handle).toLowerCase();
                var ctor = __HTML_INTERFACE_BY_TAG__[tag];
                proto = ctor ? ctor.prototype : HTMLElement.prototype;
            } else if (nodeType === 9) {
                proto = DocumentProto;
            } else if (nodeType === 3) {
                proto = Text.prototype;
            } else if (nodeType === 8) {
                proto = Comment.prototype;
            } else if (nodeType === 11) {
                proto = __rust_node_name__(handle) === '#shadow-root'
                    ? ShadowRoot.prototype
                    : DocumentFragment.prototype;
            }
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
            return __make_node_list__(__rust_children__(this.__handle__));
        };
        NodeProto.__childNodes__ = function () {
            return __make_node_list__(__rust_child_nodes__(this.__handle__));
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
                var oldChildren = this.childNodes.slice();
                __rust_set_text_content__(this.__handle__, text);
                var added = [];
                if (text) {
                    var after = this.childNodes;
                    for (var ti = 0; ti < after.length; ti++) {
                        if (oldChildren.indexOf(after[ti]) === -1) added.push(after[ti]);
                    }
                }
                __queue_mutation__(this, { type: 'childList', target: this, addedNodes: added, removedNodes: oldChildren });
            }
        };

        NodeProto.appendChild = function (child) {
            var prev = this.lastChild;
            __rust_append_child__(this.__handle__, child.__handle__);
            __queue_mutation__(this, { type: 'childList', target: this, addedNodes: [child], removedNodes: [], previousSibling: prev, nextSibling: null });
            return child;
        };
        NodeProto.removeChild = function (child) {
            var prev = child.previousSibling;
            var next = child.nextSibling;
            __rust_remove_child__(this.__handle__, child.__handle__);
            __queue_mutation__(this, { type: 'childList', target: this, addedNodes: [], removedNodes: [child], previousSibling: prev, nextSibling: next });
            return child;
        };
        NodeProto.insertBefore = function (child, reference) {
            var ref = (reference === null || reference === undefined) ? -1 : reference.__handle__;
            var prev = (reference === null || reference === undefined) ? this.lastChild : reference.previousSibling;
            var next = (reference === null || reference === undefined) ? null : reference;
            __rust_insert_before__(this.__handle__, child.__handle__, ref);
            __queue_mutation__(this, { type: 'childList', target: this, addedNodes: [child], removedNodes: [], previousSibling: prev, nextSibling: next });
            return child;
        };
        NodeProto.replaceChild = function (newChild, oldChild) {
            var prev = oldChild.previousSibling;
            var next = oldChild.nextSibling;
            __rust_replace_child__(this.__handle__, newChild.__handle__, oldChild.__handle__);
            __queue_mutation__(this, { type: 'childList', target: this, addedNodes: [newChild], removedNodes: [oldChild], previousSibling: prev, nextSibling: next });
            return oldChild;
        };
        NodeProto.remove = function () {
            var parent = this.parentNode;
            var prev = this.previousSibling;
            var next = this.nextSibling;
            __rust_remove__(this.__handle__);
            if (parent) __queue_mutation__(parent, { type: 'childList', target: parent, addedNodes: [], removedNodes: [this], previousSibling: prev, nextSibling: next });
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
        function __make_node_list__(handles) {
            var result = [];
            for (var i = 0; i < handles.length; i++) result.push(__wrap__(handles[i]));
            result.item = function (index) {
                index = Number(index);
                return index >= 0 && index < this.length ? this[index] : null;
            };
            result.namedItem = function (name) {
                name = String(name);
                for (var i = 0; i < this.length; i++) {
                    var node = this[i];
                    if (!node || node.nodeType !== 1) continue;
                    if (node.id === name || node.getAttribute('name') === name) return node;
                }
                return null;
            };
            return result;
        }
        NodeProto.querySelectorAll = function (selector) {
            return __make_node_list__(__rust_query_selector_all__(this.__handle__, String(selector)));
        };

        ElementProto.__tagName__ = function () { return __rust_tag_name__(this.__handle__); };
        ElementProto.getAttribute = function (name) {
            var value = __rust_get_attribute__(this.__handle__, String(name));
            return value === undefined ? null : value;
        };
        ElementProto.setAttribute = function (name, value) {
            var oldValue = __rust_get_attribute__(this.__handle__, String(name));
            __rust_set_attribute__(this.__handle__, String(name), String(value));
            __queue_mutation__(this, { type: 'attributes', target: this, attributeName: String(name), oldValue: oldValue === undefined ? null : oldValue });
        };
        ElementProto.hasAttribute = function (name) { return __rust_has_attribute__(this.__handle__, String(name)); };
        ElementProto.hasAttributes = function () { return __rust_attribute_names__(this.__handle__).length > 0; };
        ElementProto.getAttributeNames = function () { return __rust_attribute_names__(this.__handle__).slice(); };
        ElementProto.getAttributeNode = function (name) {
            name = String(name);
            if (!this.hasAttribute(name)) return null;
            return { nodeType: 2, nodeName: name, name: name, localName: name, value: this.getAttribute(name), nodeValue: this.getAttribute(name), ownerElement: this, specified: true };
        };
        ElementProto.removeAttribute = function (name) {
            var oldValue = __rust_get_attribute__(this.__handle__, String(name));
            __rust_remove_attribute__(this.__handle__, String(name));
            __queue_mutation__(this, { type: 'attributes', target: this, attributeName: String(name), oldValue: oldValue === undefined ? null : oldValue });
        };
        ElementProto.__id__ = function () { return __rust_get_attribute__(this.__handle__, 'id') || ''; };
        ElementProto.__setId__ = function (value) { this.setAttribute('id', String(value)); };
        ElementProto.__className__ = function () { return __rust_get_attribute__(this.__handle__, 'class') || ''; };
        ElementProto.__setClassName__ = function (value) { this.setAttribute('class', String(value)); };

        DocumentProto.__createElement__ = function (tag) { return __wrap__(__rust_create_element__(String(tag))); };
        DocumentProto.__createTextNode__ = function (text) { return __wrap__(__rust_create_text__(String(text))); };
        DocumentProto.__createDocumentFragment__ = function () { return __wrap__(__rust_create_document_fragment__()); };
        DocumentProto.__getElementById__ = function (id) {
            var handle = __rust_get_element_by_id_in__(this.__handle__, String(id));
            return handle < 0 ? null : __wrap__(handle);
        };
        DocumentProto.__querySelector__ = function (selector) {
            var handle = __rust_query_selector__(this.__handle__, String(selector));
            return handle < 0 ? null : __wrap__(handle);
        };
        DocumentProto.__querySelectorAll__ = function (selector) {
            return __make_node_list__(__rust_query_selector_all__(this.__handle__, String(selector)));
        };
        DocumentProto.__body__ = function () { return __wrap__(__rust_body_in__(this.__handle__)); };
        DocumentProto.__head__ = function () { return __wrap__(__rust_head_in__(this.__handle__)); };
        DocumentProto.__documentElement__ = function () { return __wrap__(__rust_document_element_in__(this.__handle__)); };

        DocumentProto.createElement = DocumentProto.__createElement__;
        DocumentProto.createTextNode = DocumentProto.__createTextNode__;
        DocumentProto.createDocumentFragment = DocumentProto.__createDocumentFragment__;
        DocumentProto.createElementNS = function (namespace, tag) {
            var ns = namespace === null || namespace === undefined
                ? 'http://www.w3.org/1999/xhtml'
                : String(namespace);
            return __wrap__(__rust_create_element_ns__(ns, String(tag)));
        };
        DocumentProto.importNode = function (node, deep) {
            if (!node || typeof node.cloneNode !== 'function') {
                throw new TypeError('importNode: not a Node');
            }
            return node.cloneNode(!!deep);
        };
        DocumentProto.adoptNode = function (node) {
            if (!node || typeof node.nodeType !== 'number') {
                throw new TypeError('adoptNode: not a Node');
            }
            if (node.parentNode) node.parentNode.removeChild(node);
            return node;
        };
        DocumentProto.createComment = function (text) { return __wrap__(__rust_create_comment__(String(text))); };
        Document.prototype.adoptNode = DocumentProto.adoptNode;
        Document.prototype.importNode = DocumentProto.importNode;
        Document.prototype.createElement = DocumentProto.createElement;
        Document.prototype.createTextNode = DocumentProto.createTextNode;
        Document.prototype.createComment = DocumentProto.createComment;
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
        Object.defineProperty(DocumentProto, 'title', {
            get: function () {
                var title = this.querySelector('title');
                return title ? String(title.textContent || '').trim() : '';
            },
            set: function (value) {
                var text = String(value);
                var title = this.querySelector('title');
                if (!title) {
                    title = this.createElement('title');
                    var head = this.head;
                    if (head) head.appendChild(title);
                }
                title.textContent = text;
            },
            configurable: true
        });
        function __document_collection__(selector) {
            return { get: function () { return this.querySelectorAll(selector); } };
        }
        [
            ['forms', 'form'], ['images', 'img'], ['links', 'a[href]'],
            ['scripts', 'script'], ['embeds', 'embed'], ['plugins', 'embed'],
            ['anchors', 'a[name]'], ['applets', 'applet']
        ].forEach(function (pair) {
            Object.defineProperty(DocumentProto, pair[0], __document_collection__(pair[1]));
        });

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
            this._path = [];
        }
        Event.prototype.preventDefault = function () {
            if (this.cancelable) this.defaultPrevented = true;
        };
        Event.prototype.composedPath = function () {
            var full = (this._fullPath || this._path || []).slice().reverse();
            var current = this.currentTarget;
            var currentClosed = -1;
            if (current && current.__handle__ !== undefined && typeof __rust_closed_shadow_ancestor__ === 'function') {
                currentClosed = __rust_closed_shadow_ancestor__(current.__handle__);
            }
            var visible = [];
            for (var i = 0; i < full.length; i++) {
                var node = full[i];
                var closed = -1;
                if (node && node.__handle__ !== undefined && typeof __rust_closed_shadow_ancestor__ === 'function') {
                    closed = __rust_closed_shadow_ancestor__(node.__handle__);
                }
                if (closed >= 0 && closed !== currentClosed) continue;
                visible.push(node);
            }
            return visible;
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
            if (typeof __rust_set_hover_node__ === 'function') {
                if (event.type === 'mouseover' || event.type === 'mouseenter') {
                    __rust_set_hover_node__(this.__handle__);
                } else if (event.type === 'mouseout' || event.type === 'mouseleave') {
                    __rust_set_hover_node__(-1);
                }
            }
            event._stop = false;
            event._stopImmediate = false;
            event.target = this;
            var pathHandles = __rust_event_path__(this.__handle__, !!event.composed);
            var path = [];
            for (var i = 0; i < pathHandles.length; i++) path.push(__wrap__(pathHandles[i]));
            event._path = path.slice();
            event._fullPath = path.slice();
            var targetHandle = this.__handle__;
            function setTargetFor(current) {
                var handle = __rust_retarget__(targetHandle, current.__handle__);
                event.target = handle < 0 ? event.target : __wrap__(handle);
            }
            for (var ci = 0; ci < path.length - 1; ci++) {
                event.currentTarget = path[ci];
                event.eventPhase = 1;
                setTargetFor(path[ci]);
                __call_event_listeners__(path[ci], event, 'capture');
                if (event._stop) break;
            }
            if (!event._stop) {
                event.currentTarget = this;
                event.eventPhase = 2;
                event.target = this;
                __call_event_listeners__(this, event, 'target');
            }
            if (!event._stop && event.bubbles) {
                for (var bi = path.length - 2; bi >= 0; bi--) {
                    event.currentTarget = path[bi];
                    event.eventPhase = 3;
                    setTargetFor(path[bi]);
                    __call_event_listeners__(path[bi], event, 'bubble');
                    if (event._stop) break;
                }
            }
            event.currentTarget = null;
            event.eventPhase = 0;
            event.target = this;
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
        function MutationRecord() {}
        globalThis.MutationRecord = MutationRecord;
        function __make_mutation_record__(record) {
            var normalized = Object.create(MutationRecord.prototype);
            normalized.type = record.type || 'childList';
            normalized.target = record.target || null;
            normalized.addedNodes = record.addedNodes || [];
            normalized.removedNodes = record.removedNodes || [];
            normalized.attributeName = record.attributeName === undefined ? null : record.attributeName;
            normalized.attributeNamespace = null;
            normalized.oldValue = record.oldValue === undefined ? null : record.oldValue;
            normalized.previousSibling = record.previousSibling === undefined ? null : record.previousSibling;
            normalized.nextSibling = record.nextSibling === undefined ? null : record.nextSibling;
            return normalized;
        }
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
        globalThis.MutationObserver = MutationObserver;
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

        var __slot_snapshots__ = {};
        var __slotchange_scheduled__ = false;
        function __refresh_slotchanges__() {
            if (typeof __rust_all_slots__ !== 'function' || typeof __rust_slot_assigned_nodes__ !== 'function') return;
            var handles = __rust_all_slots__();
            var seen = {};
            for (var i = 0; i < handles.length; i++) {
                var handle = handles[i];
                seen[handle] = true;
                var assigned = __rust_slot_assigned_nodes__(handle, false);
                var signature = assigned.join(',');
                var previous = __slot_snapshots__[handle];
                __slot_snapshots__[handle] = signature;
                if (previous !== undefined && previous !== signature) {
                    var slot = __wrap__(handle);
                    var event = new Event('slotchange', { bubbles: true, composed: false });
                    slot.dispatchEvent(event);
                }
            }
            var keys = Object.keys(__slot_snapshots__);
            for (var k = 0; k < keys.length; k++) {
                if (!seen[keys[k]]) delete __slot_snapshots__[keys[k]];
            }
        }
        function __schedule_slotchanges__() {
            if (__slotchange_scheduled__) return;
            if (typeof setTimeout !== 'function') {
                __refresh_slotchanges__();
                return;
            }
            __slotchange_scheduled__ = true;
            setTimeout(function () {
                __slotchange_scheduled__ = false;
                __refresh_slotchanges__();
            }, 0);
        }
        function __queue_mutation__(target, record) {
            if (typeof __rust_all_slots__ === 'function') __schedule_slotchanges__();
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
                    observer._records.push(__make_mutation_record__(record));
                    observer._schedule();
                }
            }
        }

        // Shadow DOM.
        NodeProto.getRootNode = function (options) {
            var current = this;
            while (true) {
                if (current.parentNode) {
                    current = current.parentNode;
                    continue;
                }
                if (options && options.composed && current.host) {
                    current = current.host;
                    continue;
                }
                break;
            }
            return current;
        };
        Object.defineProperty(NodeProto, 'assignedSlot', {
            get: function () {
                var handle = typeof __rust_assigned_slot__ === 'function'
                    ? __rust_assigned_slot__(this.__handle__)
                    : -1;
                return handle < 0 ? null : __wrap__(handle);
            },
            configurable: true
        });
        Object.defineProperty(ElementProto, 'slot', {
            get: function () { return this.getAttribute('slot') || ''; },
            set: function (value) { this.setAttribute('slot', String(value)); },
            configurable: true
        });
        ElementProto.assignedNodes = function (options) {
            if (String(this._tag || '').toLowerCase() !== 'slot') return [];
            var handles = __rust_slot_assigned_nodes__(this.__handle__, !!(options && options.flatten));
            var out = [];
            for (var i = 0; i < handles.length; i++) out.push(__wrap__(handles[i]));
            return out;
        };
        ElementProto.assignedElements = function (options) {
            var nodes = this.assignedNodes(options);
            var out = [];
            for (var i = 0; i < nodes.length; i++) {
                if (nodes[i].nodeType === 1) out.push(nodes[i]);
            }
            return out;
        };
        ElementProto.attachShadow = function (options) {
            var mode = (options && options.mode === 'closed') ? 'closed' : 'open';
            var handle = __rust_attach_shadow__(this.__handle__, mode);
            if (handle < 0) throw new Error('attachShadow: failed to create shadow root');
            var root = __wrap__(handle);
            root.__host__ = this;
            this.__shadowRoot__ = root;
            this.__shadowMode__ = mode;
            return root;
        };
        Object.defineProperty(ElementProto, 'shadowRoot', {
            get: function () { return this.__shadowMode__ === 'open' ? this.__shadowRoot__ : null; }
        });
        Object.defineProperty(ShadowRoot.prototype, 'host', {
            get: function () {
                if (this.__host__) return this.__host__;
                var host = __rust_shadow_host__ ? __rust_shadow_host__(this.__handle__) : -1;
                return host < 0 ? null : __wrap__(host);
            },
            configurable: true
        });

        // Constructable stylesheets and adoptedStyleSheets.
        var __adopted_styles__ = {};
        function __css_rules_from_text__(css) {
            var rules = [];
            var parts = String(css || '').split('}');
            for (var r = 0; r < parts.length; r++) {
                var piece = parts[r].trim();
                if (!piece) continue;
                rules.push({ cssText: piece + '}', type: 1 });
            }
            rules.item = function (index) { return this[index] || null; };
            return rules;
        }
        function CSSStyleSheet() {
            this._text = '';
            this._rules = [];
            this._owners = [];
        }
        CSSStyleSheet.prototype.replaceSync = function (css) {
            this._text = String(css || '');
            this._rules = __css_rules_from_text__(this._text);
            for (var i = 0; i < this._owners.length; i++) __sync_adopted_owner__(this._owners[i]);
        };
        CSSStyleSheet.prototype.replace = function (css) {
            this.replaceSync(css);
            return Promise.resolve(this);
        };
        CSSStyleSheet.prototype.insertRule = function (rule, index) {
            var rules = __css_rules_from_text__(String(rule || ''));
            var at = index === undefined ? this._rules.length : Math.max(0, Math.min(Number(index) | 0, this._rules.length));
            if (rules.length) this._rules.splice(at, 0, rules[0]);
            this._text = this._rules.map(function (r) { return r.cssText; }).join('\n');
            for (var i = 0; i < this._owners.length; i++) __sync_adopted_owner__(this._owners[i]);
            return at;
        };
        CSSStyleSheet.prototype.deleteRule = function (index) {
            var at = Number(index) | 0;
            if (at >= 0 && at < this._rules.length) this._rules.splice(at, 1);
            this._text = this._rules.map(function (r) { return r.cssText; }).join('\n');
            for (var i = 0; i < this._owners.length; i++) __sync_adopted_owner__(this._owners[i]);
        };
        Object.defineProperty(CSSStyleSheet.prototype, 'cssRules', {
            get: function () { return this._rules; },
            configurable: true
        });
        Object.defineProperty(CSSStyleSheet.prototype, 'rules', {
            get: function () { return this._rules; },
            configurable: true
        });
        globalThis.CSSStyleSheet = CSSStyleSheet;
        function __sync_adopted_owner__(owner) {
            if (!owner || owner.__handle__ === undefined || typeof __rust_set_adopted_styles__ !== 'function') return;
            var sheets = __adopted_styles__[owner.__handle__] || [];
            var css = sheets.map(function (sheet) { return sheet._text || ''; }).join('\n');
            __rust_set_adopted_styles__(owner.__handle__, css);
        }
        function __install_adopted_style_sheets__(proto) {
            Object.defineProperty(proto, 'adoptedStyleSheets', {
                get: function () {
                    if (!__adopted_styles__[this.__handle__]) __adopted_styles__[this.__handle__] = [];
                    return __adopted_styles__[this.__handle__];
                },
                set: function (list) {
                    var old = __adopted_styles__[this.__handle__] || [];
                    for (var i = 0; i < old.length; i++) {
                        var oldIndex = old[i]._owners.indexOf(this);
                        if (oldIndex >= 0) old[i]._owners.splice(oldIndex, 1);
                    }
                    var copy = [];
                    for (var j = 0; j < (list || []).length; j++) {
                        var sheet = list[j];
                        copy.push(sheet);
                        if (sheet && sheet._owners && sheet._owners.indexOf(this) === -1) sheet._owners.push(this);
                    }
                    __adopted_styles__[this.__handle__] = copy;
                    __sync_adopted_owner__(this);
                },
                configurable: true
            });
        }
        __install_adopted_style_sheets__(DocumentProto);
        __install_adopted_style_sheets__(ShadowRoot.prototype);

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

        var __runtime_scripts_started__ = {};
        function __maybe_execute_runtime_script__(node) {
            if (!node || node.nodeType !== 1 || __element_tag__(node) !== 'script') return;
            var key = node.__handle__;
            if (__runtime_scripts_started__[key]) return;
            if (!node.isConnected) return;
            __runtime_scripts_started__[key] = true;
            function finish(ok, error) {
                if (!ok && error && typeof console !== 'undefined' && console.error) {
                    console.error('[script load error]', error);
                }
                try {
                    node.dispatchEvent(new Event(ok ? 'load' : 'error', { bubbles: false }));
                } catch (e) {}
            }
            var type = String(node.getAttribute('type') || '').trim().toLowerCase();
            if (type && type !== 'text/javascript' && type !== 'application/javascript'
                && type !== 'module' && type !== 'text/ecmascript') return;
            var src = node.getAttribute('src');
            if (src === null || src === '') {
                var code = node.textContent;
                if (code && code.trim()) {
                    try { (0, eval)(code); } catch (e) {
                        finish(false, e);
                        return;
                    }
                }
                finish(true);
                return;
            }
            var url;
            try { url = new URL(src, __document_base_for_url__()).href; } catch (e) { url = src; }
            if (typeof __native_load_script__ === 'function' && type !== 'module') {
                __native_load_script__(url, function (ok, body) {
                    if (!ok) {
                        finish(false, body);
                        return;
                    }
                    try { (0, eval)(body); } catch (e) {
                        finish(false, e);
                        return;
                    }
                    finish(true);
                });
            }
        }
        function __maybe_dispatch_resource_load__(node) {
            if (!node || node.nodeType !== 1 || !node.isConnected) return;
            var tag = __element_tag__(node);
            if (tag !== 'link') return;
            var href = node.getAttribute('href');
            if (!href) return;
            var rel = String(node.getAttribute('rel') || '').toLowerCase();
            if (rel === 'preconnect' || rel === 'dns-prefetch') return;
            if (node.__noc_resource_load_scheduled__) return;
            node.__noc_resource_load_scheduled__ = true;
            function fire() {
                if (!node.isConnected) return;
                try { node.dispatchEvent(new Event('load', { bubbles: false })); } catch (e) {}
            }
            if (typeof setTimeout === 'function') setTimeout(fire, 0);
            else Promise.resolve().then(fire);
        }
        function __maybe_execute_runtime_scripts__(node) {
            if (!node) return;
            __maybe_execute_runtime_script__(node);
            __maybe_dispatch_resource_load__(node);
            var children = node.childNodes;
            for (var i = 0; i < children.length; i++) __maybe_execute_runtime_scripts__(children[i]);
        }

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
            __maybe_execute_runtime_scripts__(child);
            return result;
        };
        var __base_insertBefore__ = NodeProto.insertBefore;
        NodeProto.insertBefore = function (child, reference) {
            var result = __base_insertBefore__.call(this, child, reference);
            __call_connected__(child);
            __maybe_execute_runtime_scripts__(child);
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
                    var oldStr = String(oldToken);
                    var newStr = String(newToken);
                    var idx = items.indexOf(oldStr);
                    if (idx < 0) return false;
                    if (oldStr === newStr) return true;
                    var existing = items.indexOf(newStr);
                    if (existing >= 0) {
                        items.splice(idx, 1);
                    } else {
                        items[idx] = newStr;
                    }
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
        function __document_base_for_url__() {
            try {
                if (typeof document !== 'undefined' && document.baseURI) return document.baseURI;
            } catch (e) {}
            return location.href;
        }
        function __resolved_element_url__(el, attr, fallback_to_base) {
            var value = el.getAttribute(attr);
            if (value === null) {
                if (fallback_to_base) {
                    try { return new URL(__document_base_for_url__()).href; } catch (e) { return ''; }
                }
                return '';
            }
            try { return new URL(value, __document_base_for_url__()).href; } catch (e) { return value; }
        }
        function __reflect_url__(name, attr, fallback_to_base) {
            Object.defineProperty(ElementProto, name, {
                get: function () { return __resolved_element_url__(this, attr, !!fallback_to_base); },
                set: function (value) { this.setAttribute(attr, String(value)); },
                configurable: true
            });
        }
        function __url_part__(name, attr, part) {
            Object.defineProperty(ElementProto, name, {
                get: function () {
                    var href = __resolved_element_url__(this, attr, false);
                    if (!href) return '';
                    try { return new URL(href).href ? new URL(href)[part] : ''; } catch (e) { return ''; }
                },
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
        __reflect_url__('action', 'action', true);
        __url_part__('pathname', 'href', 'pathname');
        __url_part__('search', 'href', 'search');
        __url_part__('hash', 'href', 'hash');
        __url_part__('host', 'href', 'host');
        __url_part__('hostname', 'href', 'hostname');
        __url_part__('port', 'href', 'port');
        __url_part__('protocol', 'href', 'protocol');
        __url_part__('origin', 'href', 'origin');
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
                    if (selected >= 0) __rust_set_live_value__(this.__handle__, __option_value__(opts[selected]));
                    return;
                }
                if (tag === 'option') { this.setAttribute('value', text); return; }
                st.value = text;
                st.valueDirty = true;
                __rust_set_live_value__(this.__handle__, text);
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
        function __empty_file_list__() {
            var list = [];
            list.item = function (index) { return this[index] || null; };
            list.namedItem = function (name) {
                for (var i = 0; i < this.length; i++) {
                    if (this[i] && this[i].name === String(name)) return this[i];
                }
                return null;
            };
            return list;
        }
        Object.defineProperty(HTMLInputElement.prototype, 'files', {
            get: function () {
                if (!this.__files__) this.__files__ = __empty_file_list__();
                return this.__files__;
            },
            set: function (value) {
                if (value && typeof value.length === 'number') {
                    var list = __empty_file_list__();
                    for (var i = 0; i < value.length; i++) list.push(value[i]);
                    this.__files__ = list;
                } else {
                    this.__files__ = __empty_file_list__();
                }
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
                __rust_set_live_checked__(this.__handle__, !!value);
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
                if (idx >= 0) __rust_set_live_value__(this.__handle__, __option_value__(opts[idx]));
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
                var form = this;
                var list = __controls_in__(form);
                var all = document.querySelectorAll('input[form], select[form], textarea[form], button[form], fieldset[form], output[form]');
                for (var i = 0; i < all.length; i++) {
                    if (all[i].form === form && list.indexOf(all[i]) === -1) list.push(all[i]);
                }
                list.item = function (i) { return this[i] || null; };
                list.namedItem = function (name) {
                    name = String(name);
                    for (var i = 0; i < this.length; i++) {
                        var control = this[i];
                        if ((control.id && control.id === name)
                            || (control.getAttribute && control.getAttribute('name') === name)) {
                            return control;
                        }
                    }
                    return null;
                };
                return list;
            },
            configurable: true
        });
        function __control_supports_validation__(el) {
            var tag = __element_tag__(el);
            if (tag !== 'input' && tag !== 'textarea' && tag !== 'select') return false;
            if (el.disabled) return false;
            if (tag === 'input') {
                var inputType = el.type;
                if (inputType === 'hidden' || inputType === 'reset' || inputType === 'button'
                    || inputType === 'submit' || inputType === 'image') return false;
            }
            if ((tag === 'input' || tag === 'textarea') && el.readOnly) return false;
            return true;
        }
        function __validity_state__(el) {
            var valid = true;
            var state = {
                valueMissing: false, typeMismatch: false, patternMismatch: false,
                tooLong: false, tooShort: false, rangeUnderflow: false,
                rangeOverflow: false, stepMismatch: false, badInput: false,
                customError: false, valid: true
            };
            if (!__control_supports_validation__(el)) return state;
            var tag = __element_tag__(el);
            var type = tag === 'input' ? (el.type || 'text') : tag;
            var value = String(el.value === undefined || el.value === null ? '' : el.value);
            if (el.required) {
                if (type === 'checkbox') {
                    if (!el.checked) state.valueMissing = true;
                } else if (type === 'radio') {
                    var name = el.getAttribute('name') || '';
                    var group = name
                        ? document.querySelectorAll('input[type="radio"]')
                        : [];
                    var checked = !!el.checked;
                    for (var gi = 0; gi < group.length && !checked; gi++) {
                        if ((group[gi].getAttribute('name') || '') === name && group[gi].checked) {
                            checked = true;
                        }
                    }
                    if (!checked) state.valueMissing = true;
                } else if (value === '') {
                    state.valueMissing = true;
                }
            }
            if (type === 'email' && value !== '') {
                if (!/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(value)) state.typeMismatch = true;
            } else if (type === 'url' && value !== '') {
                if (!/^[a-zA-Z][a-zA-Z0-9+.\-]*:\/\/\S+$/.test(value)) state.typeMismatch = true;
            } else if (type === 'number' && value !== '') {
                if (!isFinite(Number(value))) state.badInput = true;
            }
            var pattern = el.getAttribute('pattern');
            if (pattern !== null && pattern !== '' && value !== '') {
                try {
                    if (!(new RegExp('^(?:' + pattern + ')$')).test(value)) {
                        state.patternMismatch = true;
                    }
                } catch (e) {}
            }
            var minAttr = el.getAttribute('minlength');
            if (minAttr !== null && minAttr !== '') {
                var minLength = Number(minAttr);
                if (isFinite(minLength) && minLength > 0 && value.length < minLength) {
                    state.tooShort = true;
                }
            }
            var maxAttr = el.getAttribute('maxlength');
            if (maxAttr !== null && maxAttr !== '') {
                var maxLength = Number(maxAttr);
                if (isFinite(maxLength) && maxLength >= 0 && value.length > maxLength) {
                    state.tooLong = true;
                }
            }
            if (el.__customValidityMessage__) state.customError = true;
            state.valid = !(state.valueMissing || state.typeMismatch || state.patternMismatch
                || state.tooLong || state.tooShort || state.rangeUnderflow
                || state.rangeOverflow || state.stepMismatch || state.badInput
                || state.customError);
            return state;
        }
        Object.defineProperty(ElementProto, 'validity', {
            get: function () { return __validity_state__(this); },
            configurable: true
        });
        Object.defineProperty(ElementProto, 'willValidate', {
            get: function () { return __control_supports_validation__(this); },
            configurable: true
        });
        Object.defineProperty(ElementProto, 'validationMessage', {
            get: function () {
                var validity = __validity_state__(this);
                if (validity.valid) return '';
                if (validity.customError) return String(this.__customValidityMessage__ || '');
                if (validity.valueMissing) return 'Please fill out this field.';
                if (validity.typeMismatch) return 'Please enter a valid value.';
                if (validity.patternMismatch) return 'Please match the requested format.';
                if (validity.tooShort) return 'Please lengthen this text.';
                if (validity.tooLong) return 'Please shorten this text.';
                return 'Please enter a valid value.';
            },
            configurable: true
        });
        ElementProto.setCustomValidity = function (message) {
            this.__customValidityMessage__ = String(message || '');
        };
        ElementProto.checkValidity = function () {
            var tag = __element_tag__(this);
            if (tag === 'form') {
                var controls = this.elements;
                var valid = true;
                for (var i = 0; i < controls.length; i++) {
                    if (controls[i].checkValidity && !controls[i].checkValidity()) valid = false;
                }
                return valid;
            }
            if (!__control_supports_validation__(this)) return true;
            if (__validity_state__(this).valid) return true;
            this.dispatchEvent(new Event('invalid', { bubbles: false, cancelable: true }));
            return false;
        };
        ElementProto.reportValidity = function () { return this.checkValidity(); };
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
        Object.defineProperty(DocumentFragment.prototype, 'innerHTML', {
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
            set: function (value) {
                var parent = this.parentNode;
                if (!parent) return;
                if (__rust_set_outer_html__(this.__handle__, String(value))) {
                    __queue_mutation__(parent, {
                        type: 'childList', target: parent,
                        addedNodes: [], removedNodes: [this]
                    });
                }
            },
            configurable: true
        });
        NodeProto.normalize = function () {
            var child = this.firstChild;
            while (child) {
                if (child.nodeType === 3) {
                    if (!child.data) {
                        var next = child.nextSibling;
                        this.removeChild(child);
                        child = next;
                        continue;
                    }
                    while (child.nextSibling && child.nextSibling.nodeType === 3) {
                        child.data = child.data + child.nextSibling.data;
                        this.removeChild(child.nextSibling);
                    }
                    child = child.nextSibling;
                } else {
                    if (child.nodeType === 1 && typeof child.normalize === 'function') {
                        child.normalize();
                    }
                    child = child.nextSibling;
                }
            }
        };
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
        Object.defineProperty(NodeProto, 'ownerDocument', {
            get: function () { return this.nodeType === 9 ? null : document; },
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

        NodeProto.focus = function () {
            var previous = __active_element__;
            __active_element__ = this;
            if (typeof __rust_set_focus_node__ === 'function') {
                __rust_set_focus_node__(this.__handle__);
            }
            if (previous !== this) {
                this.dispatchEvent(new FocusEvent('focus', { bubbles: false }));
                this.dispatchEvent(new FocusEvent('focusin', { bubbles: true }));
            }
        };
        NodeProto.blur = function () {
            var wasActive = __active_element__ === this;
            if (wasActive) __active_element__ = null;
            if (wasActive && typeof __rust_set_focus_node__ === 'function') {
                __rust_set_focus_node__(-1);
            }
            this.dispatchEvent(new FocusEvent('blur', { bubbles: false }));
            this.dispatchEvent(new FocusEvent('focusout', { bubbles: true }));
        };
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

        // ── Additional element/convenience APIs ────────────────────────────
        ElementProto.toggleAttribute = function (name, force) {
            name = String(name);
            var has = this.hasAttribute(name);
            var should = force === undefined ? !has : !!force;
            if (should && !has) this.setAttribute(name, '');
            else if (!should && has) this.removeAttribute(name);
            return should;
        };
        ElementProto.removeAttributeNode = function (attr) {
            if (!attr || !attr.name) throw new TypeError('removeAttributeNode: not an Attr');
            var name = attr.name;
            var old = this.getAttribute(name);
            if (old === null) throw new Error('NotFoundError: attribute not found');
            this.removeAttribute(name);
            return attr;
        };
        Object.defineProperty(ElementProto, 'localName', {
            get: function () { return __element_tag__(this); },
            configurable: true
        });
        Object.defineProperty(NodeProto, 'isConnected', {
            get: function () {
                var current = this;
                while (current.parentNode) current = current.parentNode;
                return current === document;
            },
            configurable: true
        });
        Object.defineProperty(NodeProto, 'firstElementChild', {
            get: function () { var kids = this.children; return kids.length ? kids[0] : null; },
            configurable: true
        });
        Object.defineProperty(NodeProto, 'lastElementChild', {
            get: function () { var kids = this.children; return kids.length ? kids[kids.length - 1] : null; },
            configurable: true
        });
        Object.defineProperty(NodeProto, 'childElementCount', {
            get: function () { return this.children.length; },
            configurable: true
        });
        Object.defineProperty(NodeProto, 'nextElementSibling', {
            get: function () {
                var sibling = this.nextSibling;
                while (sibling && sibling.nodeType !== 1) sibling = sibling.nextSibling;
                return sibling || null;
            },
            configurable: true
        });
        Object.defineProperty(NodeProto, 'previousElementSibling', {
            get: function () {
                var sibling = this.previousSibling;
                while (sibling && sibling.nodeType !== 1) sibling = sibling.previousSibling;
                return sibling || null;
            },
            configurable: true
        });
        ElementProto.setAttributeNS = function (namespace, name, value) {
            var text = String(name);
            var local = text.indexOf(':') >= 0 ? text.slice(text.indexOf(':') + 1) : text;
            this.setAttribute(local, String(value));
        };
        ElementProto.getAttributeNS = function (namespace, name) {
            var text = String(name);
            var local = text.indexOf(':') >= 0 ? text.slice(text.indexOf(':') + 1) : text;
            return this.getAttribute(local);
        };
        ElementProto.removeAttributeNS = function (namespace, name) {
            var text = String(name);
            var local = text.indexOf(':') >= 0 ? text.slice(text.indexOf(':') + 1) : text;
            this.removeAttribute(local);
        };
        ElementProto.hasAttributeNS = function (namespace, name) {
            var text = String(name);
            var local = text.indexOf(':') >= 0 ? text.slice(text.indexOf(':') + 1) : text;
            return this.hasAttribute(local);
        };
        Object.defineProperty(ElementProto, 'namespaceURI', {
            get: function () {
                if (typeof __rust_namespace_uri__ === 'function') {
                    return __rust_namespace_uri__(this.__handle__) || 'http://www.w3.org/1999/xhtml';
                }
                return 'http://www.w3.org/1999/xhtml';
            },
            configurable: true
        });
        Object.defineProperty(ElementProto, 'prefix', { get: function () { return null; }, configurable: true });
        ElementProto.scrollIntoView = function () {};
        ElementProto.scrollTo = function () {};
        ElementProto.scrollBy = function () {};
        ElementProto.scroll = function () {};
        ElementProto.setPointerCapture = function () {};
        ElementProto.releasePointerCapture = function () {};
        ElementProto.hasPointerCapture = function () { return false; };
        ElementProto.requestPointerLock = function () { return Promise.resolve(); };
        NodeProto.isSameNode = function (other) { return this === other; };
        NodeProto.isEqualNode = function (other) { return this === other; };
        NodeProto.compareDocumentPosition = function (other) {
            if (!other || this === other) return 0;
            function rootOf(n) { var c = n; while (c.parentNode) c = c.parentNode; return c; }
            if (rootOf(this) !== rootOf(other)) return 1 | 32;
            if (this.contains(other)) return 16 | 4;
            if (other.contains(this)) return 8 | 2;
            var pathA = []; for (var a = this; a; a = a.parentNode) pathA.unshift(a);
            var pathB = []; for (var b = other; b; b = b.parentNode) pathB.unshift(b);
            var i = 0;
            while (i < pathA.length && i < pathB.length && pathA[i] === pathB[i]) i++;
            var parent = pathA[i - 1];
            if (!parent) return 1 | 32;
            var siblings = parent.childNodes;
            var indexA = siblings.indexOf(pathA[i]);
            var indexB = siblings.indexOf(pathB[i]);
            return indexA < indexB ? 4 : 2;
        };
        DocumentProto.elementFromPoint = function () { return null; };
        DocumentProto.elementsFromPoint = function () { return []; };
        DocumentProto.createAttribute = function (name) {
            name = String(name);
            return { nodeType: 2, nodeName: name, name: name, localName: name, value: '', nodeValue: '', ownerElement: null, specified: true };
        };

        ElementProto.insertAdjacentHTML = function (position, html) {
            position = String(position).toLowerCase();
            var template = document.createElement('template');
            template.innerHTML = String(html);
            var fragment = template.content;
            if (position === 'beforebegin') {
                if (this.parentNode) this.parentNode.insertBefore(fragment, this);
            } else if (position === 'afterbegin') {
                var reference = this.firstChild;
                while (fragment.firstChild) this.insertBefore(fragment.firstChild, reference);
            } else if (position === 'beforeend') {
                while (fragment.firstChild) this.appendChild(fragment.firstChild);
            } else if (position === 'afterend') {
                if (this.parentNode) this.parentNode.insertBefore(fragment, this.nextSibling);
            } else {
                throw new Error('insertAdjacentHTML: invalid position');
            }
        };
        ElementProto.insertAdjacentElement = function (position, element) {
            position = String(position).toLowerCase();
            if (position === 'beforebegin') {
                if (this.parentNode) this.parentNode.insertBefore(element, this);
            } else if (position === 'afterbegin') {
                this.insertBefore(element, this.firstChild);
            } else if (position === 'beforeend') {
                this.appendChild(element);
            } else if (position === 'afterend') {
                if (this.parentNode) this.parentNode.insertBefore(element, this.nextSibling);
            }
            return element;
        };
        ElementProto.insertAdjacentText = function (position, text) {
            this.insertAdjacentElement(position, document.createTextNode(String(text)));
        };
        NodeProto.getElementsByTagName = function (tag) {
            tag = String(tag);
            if (tag === '*') return this.querySelectorAll('*');
            return this.querySelectorAll(tag.toLowerCase());
        };
        NodeProto.getElementsByClassName = function (names) {
            var classes = String(names).trim().split(/\s+/).filter(function (part) { return part.length > 0; });
            if (!classes.length) return [];
            var selector = classes.map(function (name) { return '.' + name; }).join('');
            return this.querySelectorAll(selector);
        };
        NodeProto.getElementsByName = function (name) {
            var all = this.querySelectorAll('[name]');
            name = String(name);
            var out = [];
            for (var i = 0; i < all.length; i++) if (all[i].getAttribute('name') === name) out.push(all[i]);
            return out;
        };
        ElementProto.getBoundingClientRect = function () {
            return { x: 0, y: 0, top: 0, left: 0, right: 0, bottom: 0, width: 0, height: 0 };
        };
        ElementProto.getClientRects = function () { return []; };
        ElementProto.checkVisibility = function () {
            var style = __computed_style__(this);
            return style.display !== 'none' && style.visibility !== 'hidden';
        };
        ElementProto.requestFullscreen = function () { return Promise.resolve(); };
        ElementProto.webkitRequestFullscreen = ElementProto.requestFullscreen;
        DocumentProto.exitFullscreen = function () { return Promise.resolve(); };
        Object.defineProperty(DocumentProto, 'fullscreenElement', {
            get: function () { return null; }, configurable: true
        });
        HTMLMediaElement.prototype.play = function () { return Promise.resolve(); };
        HTMLMediaElement.prototype.pause = function () {};
        HTMLMediaElement.prototype.load = function () {};
        HTMLMediaElement.prototype.canPlayType = function () { return ''; };
        Object.defineProperty(HTMLMediaElement.prototype, 'paused', {
            get: function () { return true; }, configurable: true
        });
        Object.defineProperty(HTMLMediaElement.prototype, 'ended', {
            get: function () { return false; }, configurable: true
        });
        Object.defineProperty(HTMLMediaElement.prototype, 'duration', {
            get: function () { return NaN; }, configurable: true
        });
        Object.defineProperty(HTMLMediaElement.prototype, 'currentTime', {
            get: function () { return Number(this.getAttribute('data-current-time') || 0); },
            set: function (value) { this.setAttribute('data-current-time', String(Number(value) || 0)); },
            configurable: true
        });
        Object.defineProperty(HTMLCanvasElement.prototype, 'width', {
            get: function () { var v = Number(this.getAttribute('width')); return isFinite(v) && v > 0 ? v : 300; },
            set: function (value) { this.setAttribute('width', String(Math.max(0, Number(value) | 0))); },
            configurable: true
        });
        Object.defineProperty(HTMLCanvasElement.prototype, 'height', {
            get: function () { var v = Number(this.getAttribute('height')); return isFinite(v) && v > 0 ? v : 150; },
            set: function (value) { this.setAttribute('height', String(Math.max(0, Number(value) | 0))); },
            configurable: true
        });
        function __canvas_2d_context__() {
            var noop = function () {};
            var ctx = {
                canvas: null, fillStyle: '#000000', strokeStyle: '#000000', lineWidth: 1,
                font: '10px sans-serif', textAlign: 'start', textBaseline: 'alphabetic',
                globalAlpha: 1, globalCompositeOperation: 'source-over', lineCap: 'butt',
                lineJoin: 'miter', shadowBlur: 0, shadowColor: 'rgba(0,0,0,0)',
                save: noop, restore: noop, scale: noop, rotate: noop, translate: noop,
                transform: noop, setTransform: noop, resetTransform: noop, clip: noop,
                beginPath: noop, closePath: noop, moveTo: noop, lineTo: noop, rect: noop,
                arc: noop, arcTo: noop, ellipse: noop, quadraticCurveTo: noop,
                bezierCurveTo: noop, fill: noop, stroke: noop, fillRect: noop,
                strokeRect: noop, clearRect: noop, fillText: noop, strokeText: noop,
                drawImage: noop, putImageData: noop, setLineDash: noop,
                getLineDash: function () { return []; },
                createLinearGradient: function () { return { addColorStop: noop }; },
                createRadialGradient: function () { return { addColorStop: noop }; },
                createPattern: function () { return null; },
                measureText: function (text) { return { width: String(text || '').length * 7 }; },
                getImageData: function (x, y, w, h) {
                    w = Math.max(0, Number(w) | 0); h = Math.max(0, Number(h) | 0);
                    return { width: w, height: h, data: new Uint8ClampedArray(w * h * 4) };
                },
                createImageData: function (w, h) {
                    w = Math.max(0, Number(w) | 0); h = Math.max(0, Number(h) | 0);
                    return { width: w, height: h, data: new Uint8ClampedArray(w * h * 4) };
                },
                isPointInPath: function () { return false; }
            };
            return ctx;
        }
        function CanvasRenderingContext2D() {}
        function OffscreenCanvasRenderingContext2D() {}
        function WebGLRenderingContext() {}
        function WebGL2RenderingContext() {}
        WebGL2RenderingContext.prototype = Object.create(WebGLRenderingContext.prototype);
        WebGL2RenderingContext.prototype.constructor = WebGL2RenderingContext;
        globalThis.CanvasRenderingContext2D = CanvasRenderingContext2D;
        globalThis.OffscreenCanvasRenderingContext2D = OffscreenCanvasRenderingContext2D;
        globalThis.WebGLRenderingContext = WebGLRenderingContext;
        globalThis.WebGL2RenderingContext = WebGL2RenderingContext;
        function __webgl_context__(canvas, is_webgl2, attrs) {
            var noop = function () {};
            var gl = Object.create((is_webgl2 ? WebGL2RenderingContext : WebGLRenderingContext).prototype);
            gl.canvas = canvas;
            gl.drawingBufferWidth = canvas.width || 300;
            gl.drawingBufferHeight = canvas.height || 150;
            gl.drawingBufferColorSpace = 'srgb';
            gl._lost = false;
            gl.getContextAttributes = function () {
                return {
                    alpha: attrs ? attrs.alpha !== false : true,
                    antialias: attrs ? attrs.antialias !== false : true,
                    depth: attrs ? attrs.depth !== false : true,
                    stencil: !!(attrs && attrs.stencil),
                    premultipliedAlpha: attrs ? attrs.premultipliedAlpha !== false : true,
                    preserveDrawingBuffer: !!(attrs && attrs.preserveDrawingBuffer),
                    powerPreference: (attrs && attrs.powerPreference) || 'default',
                    failIfMajorPerformanceCaveat: false
                };
            };
            gl.isContextLost = function () { return this._lost; };
            gl.getSupportedExtensions = function () { return []; };
            gl.getExtension = function () { return null; };
            gl.createShader = function (type) { return { __type: type, __source: '' }; };
            gl.createProgram = function () { return { __shaders: [] }; };
            gl.createBuffer = function () { return {}; };
            gl.createTexture = function () { return {}; };
            gl.createFramebuffer = function () { return {}; };
            gl.createRenderbuffer = function () { return {}; };
            gl.createVertexArray = function () { return {}; };
            gl.createSampler = function () { return {}; };
            gl.createQuery = function () { return {}; };
            gl.createTransformFeedback = function () { return {}; };
            gl.shaderSource = function (shader, source) { if (shader) shader.__source = String(source || ''); };
            gl.compileShader = noop;
            gl.attachShader = function (program, shader) {
                if (program && shader && program.__shaders) program.__shaders.push(shader);
            };
            gl.detachShader = noop;
            gl.linkProgram = noop;
            gl.useProgram = noop;
            gl.validateProgram = noop;
            gl.bindAttribLocation = noop;
            gl.getShaderParameter = function () { return true; };
            gl.getProgramParameter = function (program, pname) {
                // ACTIVE_UNIFORMS / ACTIVE_ATTRIBUTES / ACTIVE_UNIFORM_BLOCKS
                if (pname === 0x8B86 || pname === 0x8B89 || pname === 0x8A36) return 0;
                if (pname === 0x8B84 || pname === 0x8B88) return ''; // info log
                return true;
            };
            gl.getShaderPrecisionFormat = function () {
                return { rangeMin: 127, rangeMax: 127, precision: 23 };
            };
            gl.getShaderInfoLog = function () { return ''; };
            gl.getProgramInfoLog = function () { return ''; };
            gl.getShaderSource = function (shader) { return shader && shader.__source ? shader.__source : ''; };
            gl.getAttachedShaders = function (program) { return program && program.__shaders ? program.__shaders.slice() : []; };
            gl.getError = function () { return 0; };
            gl.getUniformLocation = function () { return {}; };
            gl.getUniformBlockIndex = function () { return 0; };
            gl.getUniformIndices = function (program, names) { return (names || []).map(function () { return 0; }); };
            gl.getActiveUniform = function () { return null; };
            gl.getActiveAttrib = function () { return null; };
            gl.getAttribLocation = function () { return -1; };
            gl.getParameter = function (pname) {
                if (pname === 0x0D33) return 4096; // MAX_TEXTURE_SIZE
                if (pname === 0x8872) return 16; // MAX_TEXTURE_IMAGE_UNITS
                if (pname === 0x8B4C || pname === 0x8B4D) return 1024; // MAX_VERTEX/FRAGMENT uniform vectors
                if (pname === 0x846E) return [1, 1]; // ALIASED_LINE_WIDTH_RANGE
                if (pname === 0x846D) return [1, 1]; // ALIASED_POINT_SIZE_RANGE
                if (pname === 0x1F02) return 'WebKit WebGL';
                if (pname === 0x1F00) return 'WebKit';
                if (pname === 0x1F01) return 'WebKit WebGL';
                if (pname === 0x8B8C) return 'WebGL 2.0 (NOC compatibility)';
                if (pname === 0x1F03) return ['WebKit WebGL'];
                if (pname === 0x0BA2 || pname === 0x0C10) return new Int32Array([0, 0, canvas.width || 300, canvas.height || 150]);
                return 0;
            };
            var noopList = [
                'activeTexture', 'attachShader', 'beginQuery', 'beginTransformFeedback',
                'bindBuffer', 'bindBufferBase', 'bindBufferRange', 'bindFramebuffer',
                'bindRenderbuffer', 'bindSampler', 'bindTexture', 'bindTransformFeedback',
                'bindVertexArray', 'blendColor', 'blendEquation', 'blendEquationSeparate',
                'blendFunc', 'blendFuncSeparate', 'blitFramebuffer', 'bufferData',
                'bufferSubData', 'clear', 'clearBufferfi', 'clearBufferfv', 'clearBufferiv',
                'clearBufferuiv', 'clearColor', 'clearDepth', 'clearStencil', 'colorMask',
                'compressedTexImage2D', 'compressedTexSubImage2D', 'copyBufferSubData',
                'copyTexImage2D', 'copyTexSubImage2D', 'cullFace', 'deleteBuffer',
                'deleteFramebuffer', 'deleteProgram', 'deleteQuery', 'deleteRenderbuffer',
                'deleteSampler', 'deleteShader', 'deleteSync', 'deleteTexture',
                'deleteTransformFeedback', 'deleteVertexArray', 'depthFunc', 'depthMask',
                'depthRange', 'disable', 'disableVertexAttribArray', 'drawArrays',
                'drawArraysInstanced', 'drawBuffers', 'drawElements', 'drawElementsInstanced',
                'drawRangeElements', 'enable', 'enableVertexAttribArray', 'endQuery',
                'endTransformFeedback', 'flush', 'framebufferRenderbuffer',
                'framebufferTexture2D', 'frontFace', 'generateMipmap', 'getBufferParameter',
                'getBufferSubData', 'getFramebufferAttachmentParameter', 'getRenderbufferParameter',
                'getTexParameter', 'getVertexAttrib', 'getVertexAttribOffset', 'hint',
                'invalidateFramebuffer', 'invalidateSubFramebuffer', 'lineWidth', 'linkProgram',
                'pixelStorei', 'polygonOffset', 'readBuffer', 'renderbufferStorage',
                'renderbufferStorageMultisample', 'sampleCoverage', 'samplerParameterf',
                'samplerParameteri', 'scissor', 'shaderBinary', 'stencilFunc',
                'stencilFuncSeparate', 'stencilMask', 'stencilMaskSeparate', 'stencilOp',
                'stencilOpSeparate', 'texImage2D', 'texParameterf', 'texParameteri',
                'texStorage2D', 'texSubImage2D', 'transformFeedbackVaryings', 'uniform1f',
                'uniform1fv', 'uniform1i', 'uniform1iv', 'uniform1ui', 'uniform2f',
                'uniform2fv', 'uniform2i', 'uniform2iv', 'uniform3f', 'uniform3fv',
                'uniform3i', 'uniform3iv', 'uniform4f', 'uniform4fv', 'uniform4i',
                'uniform4iv', 'uniformBlockBinding', 'uniformMatrix2fv', 'uniformMatrix3fv',
                'uniformMatrix4fv', 'useProgram', 'vertexAttrib1f', 'vertexAttrib2f',
                'vertexAttrib3f', 'vertexAttrib4f', 'vertexAttribDivisor',
                'vertexAttribPointer', 'viewport', 'waitSync', 'readPixels'
            ];
            for (var ni = 0; ni < noopList.length; ni++) gl[noopList[ni]] = noop;
            gl.readPixels = function (x, y, w, h, format, type, pixels) {
                if (pixels && typeof pixels.fill === 'function') pixels.fill(0);
            };
            gl.checkFramebufferStatus = function () { return 0x8CD5; }; // FRAMEBUFFER_COMPLETE
            gl.getSyncParameter = function () { return 0; };
            gl.isBuffer = function () { return true; };
            gl.isProgram = function () { return true; };
            gl.isShader = function () { return true; };
            gl.isTexture = function () { return true; };
            gl.isFramebuffer = function () { return true; };
            gl.isRenderbuffer = function () { return true; };
            gl.fenceSync = function () { return {}; };
            gl.clientWaitSync = function () { return 0x911A; };
            return gl;
        }
        var __WEBGL_CONSTANTS__ = {
            DEPTH_BUFFER_BIT: 0x100, STENCIL_BUFFER_BIT: 0x400, COLOR_BUFFER_BIT: 0x4000,
            POINTS: 0, LINES: 1, LINE_LOOP: 2, LINE_STRIP: 3, TRIANGLES: 4, TRIANGLE_STRIP: 5,
            TRIANGLE_FAN: 6, ZERO: 0, ONE: 1, SRC_COLOR: 0x300, ONE_MINUS_SRC_COLOR: 0x301,
            SRC_ALPHA: 0x302, ONE_MINUS_SRC_ALPHA: 0x303, DST_ALPHA: 0x304, ONE_MINUS_DST_ALPHA: 0x305,
            DST_COLOR: 0x306, ONE_MINUS_DST_COLOR: 0x307, SRC_ALPHA_SATURATE: 0x308,
            FUNC_ADD: 0x8006, BLEND_EQUATION: 0x8009, BLEND_EQUATION_RGB: 0x8009,
            BLEND_EQUATION_ALPHA: 0x883D, FUNC_SUBTRACT: 0x800A, FUNC_REVERSE_SUBTRACT: 0x800B,
            BLEND_DST_RGB: 0x80C8, BLEND_SRC_RGB: 0x80C9, BLEND_DST_ALPHA: 0x80CA,
            BLEND_SRC_ALPHA: 0x80CB, CONSTANT_COLOR: 0x8001, ONE_MINUS_CONSTANT_COLOR: 0x8002,
            CONSTANT_ALPHA: 0x8003, ONE_MINUS_CONSTANT_ALPHA: 0x8004, BLEND_COLOR: 0x8005,
            ARRAY_BUFFER: 0x8892, ELEMENT_ARRAY_BUFFER: 0x8893, ARRAY_BUFFER_BINDING: 0x8894,
            ELEMENT_ARRAY_BUFFER_BINDING: 0x8895, STREAM_DRAW: 0x88E0, STATIC_DRAW: 0x88E4,
            DYNAMIC_DRAW: 0x88E8, BUFFER_SIZE: 0x8764, BUFFER_USAGE: 0x8765,
            CURRENT_VERTEX_ATTRIB: 0x8626, FRONT: 0x404, BACK: 0x405, FRONT_AND_BACK: 0x408,
            CULL_FACE: 0xB44, BLEND: 0xBE2, DITHER: 0xBD0, STENCIL_TEST: 0xB90,
            DEPTH_TEST: 0xB71, SCISSOR_TEST: 0xC11, POLYGON_OFFSET_FILL: 0x8037,
            SAMPLE_ALPHA_TO_COVERAGE: 0x809E, SAMPLE_COVERAGE: 0x80A0, NO_ERROR: 0,
            INVALID_ENUM: 0x500, INVALID_VALUE: 0x501, INVALID_OPERATION: 0x502,
            OUT_OF_MEMORY: 0x505, CONTEXT_LOST_WEBGL: 0x9242, CW: 0x900, CCW: 0x901,
            LINE_WIDTH: 0xB21, ALIASED_POINT_SIZE_RANGE: 0x846D, ALIASED_LINE_WIDTH_RANGE: 0x846E,
            CULL_FACE_MODE: 0xB45, FRONT_FACE: 0xB46, DEPTH_RANGE: 0xB70, DEPTH_WRITEMASK: 0xB72,
            DEPTH_CLEAR_VALUE: 0xB73, DEPTH_FUNC: 0xB74, STENCIL_CLEAR_VALUE: 0xB91,
            STENCIL_FUNC: 0xB92, STENCIL_FAIL: 0xB94, STENCIL_PASS_DEPTH_FAIL: 0xB95,
            STENCIL_PASS_DEPTH_PASS: 0xB96, STENCIL_REF: 0xB97, STENCIL_VALUE_MASK: 0xB93,
            STENCIL_WRITEMASK: 0xB98, VIEWPORT: 0xBA2, SCISSOR_BOX: 0xC10, COLOR_CLEAR_VALUE: 0xC22,
            COLOR_WRITEMASK: 0xC23, UNPACK_ALIGNMENT: 0xCF5, PACK_ALIGNMENT: 0xD05,
            MAX_TEXTURE_SIZE: 0xD33, MAX_VIEWPORT_DIMS: 0xD3A, SUBPIXEL_BITS: 0xD50,
            RED_BITS: 0xD52, GREEN_BITS: 0xD53, BLUE_BITS: 0xD54, ALPHA_BITS: 0xD55,
            DEPTH_BITS: 0xD56, STENCIL_BITS: 0xD57, TEXTURE_2D: 0xDE1, TEXTURE: 0x1702,
            TEXTURE_CUBE_MAP: 0x8513, TEXTURE_BINDING_2D: 0x8069, TEXTURE_BINDING_CUBE_MAP: 0x8514,
            TEXTURE0: 0x84C0, ACTIVE_TEXTURE: 0x84E0, MAX_TEXTURE_IMAGE_UNITS: 0x8872,
            REPEAT: 0x2901, CLAMP_TO_EDGE: 0x812F, MIRRORED_REPEAT: 0x8370,
            NEAREST: 0x2600, LINEAR: 0x2601, NEAREST_MIPMAP_NEAREST: 0x2700,
            LINEAR_MIPMAP_NEAREST: 0x2701, NEAREST_MIPMAP_LINEAR: 0x2702,
            LINEAR_MIPMAP_LINEAR: 0x2703, TEXTURE_MAG_FILTER: 0x2800, TEXTURE_MIN_FILTER: 0x2801,
            TEXTURE_WRAP_S: 0x2802, TEXTURE_WRAP_T: 0x2803, UNSIGNED_BYTE: 0x1401,
            UNSIGNED_SHORT: 0x1403, UNSIGNED_INT: 0x1405, FLOAT: 0x1406, BYTE: 0x1400,
            SHORT: 0x1402, INT: 0x1404, HALF_FLOAT: 0x140B, RGBA: 0x1908, RGB: 0x1907,
            RGBA8: 0x8058, RGB8: 0x8051, DEPTH_COMPONENT: 0x1902, DEPTH_COMPONENT16: 0x81A5,
            DEPTH_COMPONENT24: 0x81A6, DEPTH24_STENCIL8: 0x88F0, STENCIL_INDEX8: 0x8D48,
            FRAMEBUFFER: 0x8D40, RENDERBUFFER: 0x8D41, FRAMEBUFFER_BINDING: 0x8CA6,
            RENDERBUFFER_BINDING: 0x8CA7, FRAMEBUFFER_COMPLETE: 0x8CD5,
            FRAMEBUFFER_INCOMPLETE_ATTACHMENT: 0x8CD6, FRAMEBUFFER_INCOMPLETE_MISSING_ATTACHMENT: 0x8CD7,
            FRAMEBUFFER_INCOMPLETE_DIMENSIONS: 0x8CD9, FRAMEBUFFER_UNSUPPORTED: 0x8CDD,
            COLOR_ATTACHMENT0: 0x8CE0, DEPTH_ATTACHMENT: 0x8D00, STENCIL_ATTACHMENT: 0x8D20,
            DEPTH_STENCIL_ATTACHMENT: 0x821A, NONE: 0,
            VERTEX_SHADER: 0x8B31, FRAGMENT_SHADER: 0x8B30, COMPILE_STATUS: 0x8B81,
            LINK_STATUS: 0x8B82, VALIDATE_STATUS: 0x8B83, DELETE_STATUS: 0x8B80,
            SHADER_TYPE: 0x8B4F, ACTIVE_UNIFORMS: 0x8B86, ACTIVE_ATTRIBUTES: 0x8B89,
            ACTIVE_UNIFORM_BLOCKS: 0x8A36, ACTIVE_TEXTURE_UNIT: 0x84E1,
            LOW_FLOAT: 0x8DF0, MEDIUM_FLOAT: 0x8DF1, HIGH_FLOAT: 0x8DF2,
            LOW_INT: 0x8DF3, MEDIUM_INT: 0x8DF4, HIGH_INT: 0x8DF5,
            VENDOR: 0x1F00, RENDERER: 0x1F01, VERSION: 0x1F02,
            SHADING_LANGUAGE_VERSION: 0x8B8C, EXTENSIONS: 0x1F03,
            VERTEX_ATTRIB_ARRAY_ENABLED: 0x8622, VERTEX_ATTRIB_ARRAY_SIZE: 0x8623,
            VERTEX_ATTRIB_ARRAY_STRIDE: 0x8624, VERTEX_ATTRIB_ARRAY_TYPE: 0x8625,
            VERTEX_ATTRIB_ARRAY_NORMALIZED: 0x886A, VERTEX_ATTRIB_ARRAY_POINTER: 0x8645,
            VERTEX_ATTRIB_ARRAY_BUFFER_BINDING: 0x889F, CURRENT_PROGRAM: 0x8B8D,
            UNPACK_FLIP_Y_WEBGL: 0x9240, UNPACK_PREMULTIPLY_ALPHA_WEBGL: 0x9241,
            UNPACK_COLORSPACE_CONVERSION_WEBGL: 0x9243, BROWSER_DEFAULT_WEBGL: 0x9244,
            MAX_COMBINED_TEXTURE_IMAGE_UNITS: 0x8B4D, MAX_VERTEX_TEXTURE_IMAGE_UNITS: 0x8B4C,
            MAX_FRAGMENT_UNIFORM_VECTORS: 0x8DFD, MAX_VERTEX_UNIFORM_VECTORS: 0x8DFB,
            MAX_VARYING_VECTORS: 0x8DFC, MAX_SAMPLES: 0x8D57, MAX_RENDERBUFFER_SIZE: 0x84E8,
            SAMPLES: 0x80A9, STENCIL_INDEX: 0x1901, UNSIGNED_SHORT_4_4_4_4: 0x8033,
            UNSIGNED_SHORT_5_5_5_1: 0x8034, UNSIGNED_SHORT_5_6_5: 0x8363,
            ALWAYS: 0x207, NEVER: 0x200, LESS: 0x201, EQUAL: 0x202, LEQUAL: 0x203,
            GREATER: 0x204, NOTEQUAL: 0x205, GEQUAL: 0x206, KEEP: 0x1E00, REPLACE: 0x1E01,
            INCR: 0x1E02, DECR: 0x1E03, INVERT: 0x150A, INCR_WRAP: 0x8507, DECR_WRAP: 0x8508
        };
        for (var glName in __WEBGL_CONSTANTS__) {
            WebGLRenderingContext.prototype[glName] = __WEBGL_CONSTANTS__[glName];
            WebGL2RenderingContext.prototype[glName] = __WEBGL_CONSTANTS__[glName];
        }
        function __canvas_get_context__(canvas, type, attrs) {
            var kind = String(type || '').toLowerCase();
            if (kind === '2d') {
                if (!canvas.__ctx2d__) {
                    canvas.__ctx2d__ = __canvas_2d_context__();
                    canvas.__ctx2d__.canvas = canvas;
                }
                return canvas.__ctx2d__;
            }
            if (kind === 'webgl' || kind === 'experimental-webgl' || kind === 'webgl2') {
                var key = kind === 'webgl2' ? '__ctxgl2__' : '__ctxgl__';
                if (!canvas[key]) {
                    canvas[key] = __webgl_context__(canvas, kind === 'webgl2', attrs);
                }
                return canvas[key];
            }
            return null;
        }
        HTMLCanvasElement.prototype.getContext = function (type, attrs) {
            return __canvas_get_context__(this, type, attrs);
        };
        function OffscreenCanvas(width, height) {
            if (!(this instanceof OffscreenCanvas)) return new OffscreenCanvas(width, height);
            this.width = width === undefined ? 300 : Number(width) | 0;
            this.height = height === undefined ? 150 : Number(height) | 0;
            this.transferToImageBitmap = function () { return { width: this.width, height: this.height }; };
            this.convertToBlob = function () { return Promise.resolve(null); };
        }
        OffscreenCanvas.prototype.getContext = function (type, attrs) {
            return __canvas_get_context__(this, type, attrs);
        };
        globalThis.OffscreenCanvas = OffscreenCanvas;
        HTMLCanvasElement.prototype.toDataURL = function () { return 'data:image/png;base64,'; };
        HTMLCanvasElement.prototype.toBlob = function (callback) {
            if (typeof callback === 'function') setTimeout(function () { callback(null); }, 0);
        };
        HTMLCanvasElement.prototype.captureStream = function () { return null; };
        HTMLDialogElement.prototype.show = function () { this.setAttribute('open', ''); };
        HTMLDialogElement.prototype.showModal = function () { this.setAttribute('open', ''); };
        HTMLDialogElement.prototype.close = function (returnValue) {
            this.removeAttribute('open');
            if (returnValue !== undefined) this.returnValue = String(returnValue);
            this.dispatchEvent(new Event('close'));
        };
        Object.defineProperty(HTMLDialogElement.prototype, 'open', {
            get: function () { return this.hasAttribute('open'); },
            set: function (value) { if (value) this.setAttribute('open', ''); else this.removeAttribute('open'); },
            configurable: true
        });
        ElementProto.animate = function () {
            return {
                finished: Promise.resolve(),
                onfinish: null,
                cancel: function () {}, play: function () {}, pause: function () {}, finish: function () {},
                addEventListener: function () {}, removeEventListener: function () {}
            };
        };
        ElementProto.getAnimations = function () { return []; };
        ['offsetWidth', 'offsetHeight', 'offsetTop', 'offsetLeft', 'clientWidth', 'clientHeight',
         'scrollWidth', 'scrollHeight', 'scrollTop', 'scrollLeft'].forEach(function (name) {
            Object.defineProperty(ElementProto, name, {
                get: function () { return 0; },
                set: function (_value) {},
                configurable: true
            });
        });
        NodeProto.append = function () {
            for (var i = 0; i < arguments.length; i++) {
                var node = arguments[i];
                if (typeof node === 'string') node = document.createTextNode(node);
                this.appendChild(node);
            }
        };
        NodeProto.prepend = function () {
            var first = this.firstChild;
            for (var i = 0; i < arguments.length; i++) {
                var node = arguments[i];
                if (typeof node === 'string') node = document.createTextNode(node);
                this.insertBefore(node, first);
            }
        };
        NodeProto.before = function () {
            var parent = this.parentNode;
            if (!parent) return;
            for (var i = 0; i < arguments.length; i++) {
                var node = arguments[i];
                if (typeof node === 'string') node = document.createTextNode(node);
                parent.insertBefore(node, this);
            }
        };
        NodeProto.after = function () {
            var parent = this.parentNode;
            if (!parent) return;
            var reference = this.nextSibling;
            for (var i = 0; i < arguments.length; i++) {
                var node = arguments[i];
                if (typeof node === 'string') node = document.createTextNode(node);
                parent.insertBefore(node, reference);
            }
        };
        NodeProto.replaceWith = function () {
            var parent = this.parentNode;
            if (!parent) return;
            for (var i = 0; i < arguments.length; i++) {
                var node = arguments[i];
                if (typeof node === 'string') node = document.createTextNode(node);
                parent.insertBefore(node, this);
            }
            parent.removeChild(this);
        };
        ElementProto.replaceChildren = function () {
            this.textContent = '';
            for (var i = 0; i < arguments.length; i++) {
                var node = arguments[i];
                if (typeof node === 'string') node = document.createTextNode(node);
                this.appendChild(node);
            }
        };

        function __attr_node__(el, name, value) {
            return {
                nodeType: 2, nodeName: name, name: name, localName: name,
                value: value, nodeValue: value, ownerElement: el, specified: true
            };
        }
        var __attribute_maps__ = {};
        function __attributes_proxy__(el) {
            var key = el.__handle__;
            if (__attribute_maps__[key]) return __attribute_maps__[key];
            function names() { return __rust_attribute_names__(key); }
            function nodeAt(index) {
                var ns = names();
                if (index < 0 || index >= ns.length) return undefined;
                return __attr_node__(el, ns[index], el.getAttribute(ns[index]));
            }
            var api = new Proxy({}, {
                get: function (target, prop) {
                    if (prop === 'length') return names().length;
                    if (typeof prop === 'string' && /^[0-9]+$/.test(prop)) return nodeAt(Number(prop));
                    if (prop === 'item') return function (i) { return nodeAt(Number(i)) || null; };
                    if (prop === 'getNamedItem') {
                        return function (n) {
                            n = String(n);
                            return el.hasAttribute(n) ? __attr_node__(el, n, el.getAttribute(n)) : null;
                        };
                    }
                    if (prop === 'removeNamedItem') {
                        return function (n) {
                            n = String(n);
                            var old = el.getAttribute(n);
                            if (old === null) throw new Error('NotFoundError: attribute not found');
                            el.removeAttribute(n);
                            return __attr_node__(el, n, old);
                        };
                    }
                    if (prop === 'forEach') {
                        return function (cb, thisArg) {
                            var ns = names();
                            for (var i = 0; i < ns.length; i++) cb.call(thisArg, __attr_node__(el, ns[i], el.getAttribute(ns[i])), i, api);
                        };
                    }
                    if (typeof Symbol !== 'undefined' && prop === Symbol.iterator) {
                        return function () {
                            var ns = names();
                            var items = [];
                            for (var i = 0; i < ns.length; i++) items.push(__attr_node__(el, ns[i], el.getAttribute(ns[i])));
                            return items[Symbol.iterator]();
                        };
                    }
                    return target[prop];
                },
                ownKeys: function () {
                    var ns = names();
                    var keys = [];
                    for (var i = 0; i < ns.length; i++) keys.push(String(i));
                    return keys;
                },
                getOwnPropertyDescriptor: function (_target, prop) {
                    var ns = names();
                    if (typeof prop === 'string' && /^[0-9]+$/.test(prop) && Number(prop) < ns.length) {
                        return { value: nodeAt(Number(prop)), writable: false, enumerable: true, configurable: true };
                    }
                    return undefined;
                }
            });
            __attribute_maps__[key] = api;
            return api;
        }
        Object.defineProperty(ElementProto, 'attributes', {
            get: function () { return __attributes_proxy__(this); },
            configurable: true
        });
        function __token_list__(el, attr, supported) {
            function tokens() {
                var raw = el.getAttribute(attr) || '';
                return raw.split(/\s+/).filter(function (part) { return part.length > 0; });
            }
            function write(items) { el.setAttribute(attr, items.join(' ')); }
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
                        var idx = items.indexOf(String(arguments[i]));
                        if (idx >= 0) items.splice(idx, 1);
                    }
                    write(items);
                },
                contains: function (token) { return tokens().indexOf(String(token)) >= 0; },
                toggle: function (token, force) {
                    var has = this.contains(token);
                    if (force === true || (force === undefined && !has)) { this.add(token); return true; }
                    if (force === false || (force === undefined && has)) { this.remove(token); return false; }
                    return has;
                },
                replace: function (a, b) {
                    var items = tokens();
                    var idx = items.indexOf(String(a));
                    if (idx < 0) return false;
                    var nb = String(b);
                    if (a === b) return true;
                    var existing = items.indexOf(nb);
                    if (existing >= 0) items.splice(idx, 1); else items[idx] = nb;
                    write(items);
                    return true;
                },
                supports: function (token) { return !!supported && !!supported[String(token)]; },
                item: function (i) { return tokens()[i] || null; },
                toString: function () { return el.getAttribute(attr) || ''; }
            };
            Object.defineProperty(api, 'length', { get: function () { return tokens().length; } });
            Object.defineProperty(api, 'value', {
                get: function () { return el.getAttribute(attr) || ''; },
                set: function (v) { el.setAttribute(attr, String(v)); }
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
        Object.defineProperty(ElementProto, 'relList', {
            get: function () {
                return __token_list__(this, 'rel', {
                    stylesheet: 1, alternate: 1, preload: 1, prefetch: 1, icon: 1,
                    manifest: 1, canonical: 1, 'dns-prefetch': 1, modulepreload: 1,
                    noopener: 1, noreferrer: 1, author: 1, help: 1, license: 1, next: 1, prev: 1
                });
            },
            configurable: true
        });

        // Template content: parsed template children are moved lazily into a
        // document fragment, matching the HTMLTemplateElement.content model.
        var __template_contents__ = {};
        Object.defineProperty(ElementProto, 'content', {
            get: function () {
                if (__element_tag__(this) !== 'template') {
                    var value = this.getAttribute('content');
                    return value === null ? '' : value;
                }
                var key = this.__handle__;
                if (!__template_contents__[key]) {
                    var fragment = document.createDocumentFragment();
                    var kids = this.childNodes.slice();
                    for (var i = 0; i < kids.length; i++) fragment.appendChild(kids[i]);
                    __template_contents__[key] = fragment;
                }
                return __template_contents__[key];
            },
            set: function (value) {
                if (__element_tag__(this) !== 'template') this.setAttribute('content', String(value));
            },
            configurable: true
        });

        // ── TreeWalker / NodeIterator / NodeFilter ─────────────────────────
        var NodeFilter = {
            SHOW_ALL: 0xFFFFFFFF, SHOW_ELEMENT: 1, SHOW_ATTRIBUTE: 2, SHOW_TEXT: 4,
            SHOW_CDATA_SECTION: 8, SHOW_ENTITY_REFERENCE: 16, SHOW_ENTITY: 32,
            SHOW_PROCESSING_INSTRUCTION: 64, SHOW_COMMENT: 128, SHOW_DOCUMENT: 256,
            SHOW_DOCUMENT_TYPE: 512, SHOW_DOCUMENT_FRAGMENT: 1024, SHOW_NOTATION: 2048,
            FILTER_ACCEPT: 1, FILTER_REJECT: 2, FILTER_SKIP: 3
        };
        globalThis.NodeFilter = NodeFilter;
        function __node_filter_bit__(node) {
            switch (node.nodeType) {
                case 1: return 1;
                case 2: return 2;
                case 3: return 4;
                case 4: return 8;
                case 7: return 64;
                case 8: return 128;
                case 9: return 256;
                case 10: return 512;
                case 11: return 1024;
                default: return 0;
            }
        }
        function __walker_accept__(node, whatToShow, filter) {
            var mask = whatToShow === undefined ? 0xFFFFFFFF : (whatToShow >>> 0);
            if ((mask & __node_filter_bit__(node)) === 0) return NodeFilter.FILTER_SKIP;
            if (!filter) return NodeFilter.FILTER_ACCEPT;
            try {
                if (typeof filter === 'function') return filter(node);
                if (typeof filter.acceptNode === 'function') return filter.acceptNode(node);
            } catch (e) {}
            return NodeFilter.FILTER_ACCEPT;
        }
        function __collect_walker__(root, whatToShow, filter, includeRoot) {
            var items = [];
            var virtualParents = [];
            function visit(node, virtualParent, isRoot) {
                var verdict = isRoot ? NodeFilter.FILTER_ACCEPT : __walker_accept__(node, whatToShow, filter);
                if (verdict === NodeFilter.FILTER_REJECT) return;
                var nextParent = virtualParent;
                if (verdict === NodeFilter.FILTER_ACCEPT) {
                    items.push(node);
                    virtualParents.push(virtualParent);
                    nextParent = node;
                }
                var kids = node.childNodes;
                for (var i = 0; i < kids.length; i++) visit(kids[i], nextParent, false);
            }
            if (includeRoot) {
                var rootVerdict = __walker_accept__(root, whatToShow, filter);
                if (rootVerdict === NodeFilter.FILTER_REJECT) return { items: [], parents: [] };
                var rootParent = null;
                if (rootVerdict === NodeFilter.FILTER_ACCEPT) {
                    items.push(root);
                    virtualParents.push(null);
                    rootParent = root;
                }
                var rootKids = root.childNodes;
                for (var i = 0; i < rootKids.length; i++) visit(rootKids[i], rootParent, false);
            } else {
                visit(root, null, true);
            }
            return { items: items, parents: virtualParents };
        }
        function __walker_state__(root, whatToShow, filter, includeRoot) {
            var collected = __collect_walker__(root, whatToShow, filter, includeRoot);
            return { root: root, whatToShow: whatToShow, filter: filter, items: collected.items, parents: collected.parents };
        }
        function __children_of_walker__(state, node) {
            var out = [];
            for (var i = 0; i < state.items.length; i++) {
                if (state.parents[i] === node) out.push(state.items[i]);
            }
            return out;
        }
        function TreeWalker(root, whatToShow, filter) {
            if (!(this instanceof TreeWalker)) return new TreeWalker(root, whatToShow, filter);
            this.root = root;
            this.whatToShow = whatToShow === undefined ? 0xFFFFFFFF : whatToShow;
            this.filter = filter || null;
            this.currentNode = root;
            this._state = __walker_state__(root, this.whatToShow, this.filter, false);
            this._refresh = function () {
                this._state = __walker_state__(this.root, this.whatToShow, this.filter, false);
            };
        }
        TreeWalker.prototype._setCurrent = function (node) { this.currentNode = node || this.root; };
        TreeWalker.prototype.parentNode = function () {
            if (this.currentNode === this.root) return null;
            var idx = this._state.items.indexOf(this.currentNode);
            if (idx < 0) return null;
            var parent = this._state.parents[idx];
            if (!parent) return null;
            this.currentNode = parent;
            return parent;
        };
        TreeWalker.prototype.nextNode = function () {
            var idx = this._state.items.indexOf(this.currentNode);
            var next = idx + 1;
            if (next >= this._state.items.length) return null;
            this.currentNode = this._state.items[next];
            return this.currentNode;
        };
        TreeWalker.prototype.previousNode = function () {
            var idx = this._state.items.indexOf(this.currentNode);
            if (idx <= 0) return null;
            this.currentNode = this._state.items[idx - 1];
            return this.currentNode;
        };
        TreeWalker.prototype.firstChild = function () {
            var kids = __children_of_walker__(this._state, this.currentNode);
            if (!kids.length) return null;
            this.currentNode = kids[0];
            return this.currentNode;
        };
        TreeWalker.prototype.lastChild = function () {
            var kids = __children_of_walker__(this._state, this.currentNode);
            if (!kids.length) return null;
            this.currentNode = kids[kids.length - 1];
            return this.currentNode;
        };
        TreeWalker.prototype.nextSibling = function () {
            if (this.currentNode === this.root) return null;
            var idx = this._state.items.indexOf(this.currentNode);
            if (idx < 0) return null;
            var siblings = __children_of_walker__(this._state, this._state.parents[idx]);
            var pos = siblings.indexOf(this.currentNode);
            if (pos < 0 || pos + 1 >= siblings.length) return null;
            this.currentNode = siblings[pos + 1];
            return this.currentNode;
        };
        TreeWalker.prototype.previousSibling = function () {
            if (this.currentNode === this.root) return null;
            var idx = this._state.items.indexOf(this.currentNode);
            if (idx < 0) return null;
            var siblings = __children_of_walker__(this._state, this._state.parents[idx]);
            var pos = siblings.indexOf(this.currentNode);
            if (pos <= 0) return null;
            this.currentNode = siblings[pos - 1];
            return this.currentNode;
        };
        function NodeIterator(root, whatToShow, filter) {
            if (!(this instanceof NodeIterator)) return new NodeIterator(root, whatToShow, filter);
            this.root = root;
            this.whatToShow = whatToShow === undefined ? 0xFFFFFFFF : whatToShow;
            this.filter = filter || null;
            this.referenceNode = root;
            this.pointerBeforeReferenceNode = true;
            this._state = __walker_state__(root, this.whatToShow, this.filter, true);
            this._index = -1;
            this._refresh = function () {
                this._state = __walker_state__(this.root, this.whatToShow, this.filter, true);
                this._index = -1;
            };
        }
        Object.defineProperty(NodeIterator.prototype, 'currentNode', {
            get: function () { return this._index >= 0 && this._index < this._state.items.length ? this._state.items[this._index] : this.root; }
        });
        NodeIterator.prototype.nextNode = function () {
            if (this._index + 1 >= this._state.items.length) return null;
            this._index += 1;
            this.referenceNode = this._state.items[this._index];
            this.pointerBeforeReferenceNode = false;
            return this.referenceNode;
        };
        NodeIterator.prototype.previousNode = function () {
            if (this._index <= 0) return null;
            this._index -= 1;
            this.referenceNode = this._state.items[this._index];
            this.pointerBeforeReferenceNode = true;
            return this.referenceNode;
        };
        NodeIterator.prototype.detach = function () {};
        globalThis.NodeFilter = NodeFilter;
        globalThis.TreeWalker = TreeWalker;
        globalThis.NodeIterator = NodeIterator;
        DocumentProto.createTreeWalker = function (root, whatToShow, filter) {
            return new TreeWalker(root, whatToShow, filter);
        };
        DocumentProto.createNodeIterator = function (root, whatToShow, filter) {
            return new NodeIterator(root, whatToShow, filter);
        };

        // ── Range / Selection ──────────────────────────────────────────────
        function Range() {
            this.startContainer = null;
            this.startOffset = 0;
            this.endContainer = null;
            this.endOffset = 0;
            this.collapsed = true;
        }
        Range.prototype.selectNodeContents = function (node) {
            this.startContainer = node;
            this.endContainer = node;
            this.startOffset = 0;
            if (node.nodeType === 3 || node.nodeType === 8) {
                this.endOffset = String(node.data || '').length;
            } else {
                this.endOffset = node.childNodes.length;
            }
            this._updateCollapsed();
        };
        Range.prototype.setStart = function (node, offset) {
            this.startContainer = node;
            this.startOffset = Number(offset) || 0;
            this._updateCollapsed();
        };
        Range.prototype.setEnd = function (node, offset) {
            this.endContainer = node;
            this.endOffset = Number(offset) || 0;
            this._updateCollapsed();
        };
        Range.prototype._updateCollapsed = function () {
            this.collapsed = this.startContainer === this.endContainer && this.startOffset === this.endOffset;
        };
        Range.prototype.getBoundingClientRect = function () {
            return { x: 0, y: 0, top: 0, left: 0, right: 0, bottom: 0, width: 0, height: 0 };
        };
        Range.prototype.toString = function () {
            if (!this.startContainer || !this.endContainer) return '';
            if (this.startContainer === this.endContainer) {
                var node = this.startContainer;
                if (node.nodeType === 3 || node.nodeType === 8) {
                    return String(node.data || '').slice(this.startOffset, this.endOffset);
                }
                var out = '';
                var kids = node.childNodes;
                var start = Math.max(0, this.startOffset);
                var end = Math.min(kids.length, this.endOffset);
                for (var i = start; i < end; i++) out += kids[i].textContent || '';
                return out;
            }
            return String(this.endContainer.textContent || '');
        };
        function Selection() { this._ranges = []; }
        Object.defineProperty(Selection.prototype, 'rangeCount', { get: function () { return this._ranges.length; } });
        Object.defineProperty(Selection.prototype, 'isCollapsed', {
            get: function () { return this._ranges.length === 0 || this._ranges[0].collapsed; }
        });
        Object.defineProperty(Selection.prototype, 'anchorNode', {
            get: function () { return this._ranges.length ? this._ranges[0].startContainer : null; }
        });
        Object.defineProperty(Selection.prototype, 'focusNode', {
            get: function () { return this._ranges.length ? this._ranges[0].endContainer : null; }
        });
        Selection.prototype.removeAllRanges = function () { this._ranges = []; };
        Selection.prototype.addRange = function (range) { this._ranges.push(range); };
        Selection.prototype.getRangeAt = function (index) { return this._ranges[index] || null; };
        Selection.prototype.collapse = function (node, offset) {
            var r = new Range(); r.setStart(node, offset || 0); r.setEnd(node, offset || 0);
            this._ranges = [r];
        };
        Selection.prototype.selectAllChildren = function (node) {
            var r = new Range(); r.selectNodeContents(node); this._ranges = [r];
        };
        Selection.prototype.toString = function () {
            var out = '';
            for (var i = 0; i < this._ranges.length; i++) out += this._ranges[i].toString();
            return out;
        };
        var __selection__ = new Selection();
        DocumentProto.createRange = function () { return new Range(); };
        DocumentProto.getSelection = function () { return __selection__; };
        globalThis.Range = Range;
        globalThis.Selection = Selection;
        try { globalThis.getSelection = function () { return __selection__; }; } catch (e) {}

        // ── Additional event classes ───────────────────────────────────────
        function MessageEvent(type, options) {
            options = options || {};
            Event.call(this, type, options);
            this.data = options.data === undefined ? null : options.data;
            this.origin = options.origin === undefined ? '' : String(options.origin);
            this.lastEventId = options.lastEventId === undefined ? '' : String(options.lastEventId);
            this.source = options.source === undefined ? null : options.source;
            this.ports = options.ports || [];
        }
        MessageEvent.prototype = Object.create(Event.prototype);
        MessageEvent.prototype.constructor = MessageEvent;
        function ErrorEvent(type, options) {
            options = options || {};
            Event.call(this, type, options);
            this.message = options.message === undefined ? '' : String(options.message);
            this.filename = options.filename === undefined ? '' : String(options.filename);
            this.lineno = options.lineno === undefined ? 0 : Number(options.lineno);
            this.colno = options.colno === undefined ? 0 : Number(options.colno);
            this.error = options.error === undefined ? null : options.error;
        }
        ErrorEvent.prototype = Object.create(Event.prototype);
        ErrorEvent.prototype.constructor = ErrorEvent;
        function PromiseRejectionEvent(type, options) {
            options = options || {};
            Event.call(this, type, options);
            this.reason = options.reason;
            this.promise = options.promise === undefined ? null : options.promise;
        }
        PromiseRejectionEvent.prototype = Object.create(Event.prototype);
        PromiseRejectionEvent.prototype.constructor = PromiseRejectionEvent;
        function PointerEvent(type, options) {
            options = options || {};
            MouseEvent.call(this, type, options);
            this.pointerId = options.pointerId === undefined ? 0 : Number(options.pointerId);
            this.width = options.width === undefined ? 1 : Number(options.width);
            this.height = options.height === undefined ? 1 : Number(options.height);
            this.pressure = options.pressure === undefined ? 0 : Number(options.pressure);
            this.tangentialPressure = options.tangentialPressure === undefined ? 0 : Number(options.tangentialPressure);
            this.tiltX = options.tiltX === undefined ? 0 : Number(options.tiltX);
            this.tiltY = options.tiltY === undefined ? 0 : Number(options.tiltY);
            this.pointerType = options.pointerType === undefined ? '' : String(options.pointerType);
            this.isPrimary = !!options.isPrimary;
        }
        PointerEvent.prototype = Object.create(MouseEvent.prototype);
        PointerEvent.prototype.constructor = PointerEvent;
        function WheelEvent(type, options) {
            options = options || {};
            MouseEvent.call(this, type, options);
            this.deltaX = options.deltaX === undefined ? 0 : Number(options.deltaX);
            this.deltaY = options.deltaY === undefined ? 0 : Number(options.deltaY);
            this.deltaZ = options.deltaZ === undefined ? 0 : Number(options.deltaZ);
            this.deltaMode = options.deltaMode === undefined ? 0 : Number(options.deltaMode);
        }
        WheelEvent.prototype = Object.create(MouseEvent.prototype);
        WheelEvent.prototype.constructor = WheelEvent;
        function DragEvent(type, options) {
            options = options || {};
            MouseEvent.call(this, type, options);
            this.dataTransfer = options.dataTransfer === undefined ? null : options.dataTransfer;
        }
        DragEvent.prototype = Object.create(MouseEvent.prototype);
        DragEvent.prototype.constructor = DragEvent;
        function ClipboardEvent(type, options) {
            options = options || {};
            Event.call(this, type, options);
            this.clipboardData = options.clipboardData === undefined ? null : options.clipboardData;
        }
        ClipboardEvent.prototype = Object.create(Event.prototype);
        ClipboardEvent.prototype.constructor = ClipboardEvent;
        function CompositionEvent(type, options) {
            options = options || {};
            Event.call(this, type, options);
            this.data = options.data === undefined ? '' : String(options.data);
        }
        CompositionEvent.prototype = Object.create(Event.prototype);
        CompositionEvent.prototype.constructor = CompositionEvent;
        function AnimationEvent(type, options) {
            options = options || {};
            Event.call(this, type, options);
            this.animationName = options.animationName === undefined ? '' : String(options.animationName);
            this.elapsedTime = options.elapsedTime === undefined ? 0 : Number(options.elapsedTime);
            this.pseudoElement = options.pseudoElement === undefined ? '' : String(options.pseudoElement);
        }
        AnimationEvent.prototype = Object.create(Event.prototype);
        AnimationEvent.prototype.constructor = AnimationEvent;
        function TransitionEvent(type, options) {
            options = options || {};
            Event.call(this, type, options);
            this.propertyName = options.propertyName === undefined ? '' : String(options.propertyName);
            this.elapsedTime = options.elapsedTime === undefined ? 0 : Number(options.elapsedTime);
            this.pseudoElement = options.pseudoElement === undefined ? '' : String(options.pseudoElement);
        }
        TransitionEvent.prototype = Object.create(Event.prototype);
        TransitionEvent.prototype.constructor = TransitionEvent;
        globalThis.Event = Event;
        globalThis.CustomEvent = CustomEvent;
        globalThis.MouseEvent = MouseEvent;
        globalThis.PointerEvent = PointerEvent;
        globalThis.WheelEvent = WheelEvent;
        globalThis.DragEvent = DragEvent;
        globalThis.ClipboardEvent = ClipboardEvent;
        globalThis.CompositionEvent = CompositionEvent;
        globalThis.AnimationEvent = AnimationEvent;
        globalThis.TransitionEvent = TransitionEvent;
        globalThis.KeyboardEvent = KeyboardEvent;
        globalThis.FocusEvent = FocusEvent;
        globalThis.InputEvent = InputEvent;
        globalThis.MessageEvent = MessageEvent;
        globalThis.ErrorEvent = ErrorEvent;
        globalThis.PromiseRejectionEvent = PromiseRejectionEvent;

        // ── DOMParser and viewport observers ──────────────────────────────
        function DOMParser() {}
        DOMParser.prototype.parseFromString = function (markup, type) {
            if (String(type || '').toLowerCase() !== 'text/html') {
                throw new Error('DOMParser: only text/html is supported');
            }
            var handle = __rust_parse_html_fragment__(String(markup));
            return __wrap_parsed_document__(handle);
        };
        globalThis.DOMParser = DOMParser;
        function __zero_rect__() {
            return { x: 0, y: 0, top: 0, left: 0, right: 0, bottom: 0, width: 0, height: 0, toJSON: function () { return {}; } };
        }
        function IntersectionObserver(callback, options) {
            if (!(this instanceof IntersectionObserver)) return new IntersectionObserver(callback, options);
            this._callback = callback;
            this.root = (options && options.root) || null;
            this.rootMargin = (options && options.rootMargin) || '0px';
            this.thresholds = (options && options.thresholds) || [0];
            this._targets = [];
            this._scheduled = false;
        }
        IntersectionObserver.prototype.observe = function (target) {
            if (!target || this._targets.indexOf(target) >= 0) return;
            this._targets.push(target);
            if (this._scheduled) return;
            this._scheduled = true;
            var observer = this;
            Promise.resolve().then(function () {
                observer._scheduled = false;
                if (!observer._targets.length) return;
                var entries = observer._targets.map(function (t) {
                    return {
                        target: t, root: observer.root, intersectionRatio: 1, isIntersecting: true,
                        boundingClientRect: __zero_rect__(), intersectionRect: __zero_rect__(),
                        rootBounds: __zero_rect__(), time: 0
                    };
                });
                try { observer._callback(entries, observer); } catch (e) {}
            });
        };
        IntersectionObserver.prototype.unobserve = function (target) {
            var idx = this._targets.indexOf(target);
            if (idx >= 0) this._targets.splice(idx, 1);
        };
        IntersectionObserver.prototype.disconnect = function () { this._targets = []; };
        IntersectionObserver.prototype.takeRecords = function () { return []; };
        function ResizeObserver(callback) {
            if (!(this instanceof ResizeObserver)) return new ResizeObserver(callback);
            this._callback = callback;
            this._targets = [];
            this._scheduled = false;
        }
        ResizeObserver.prototype.observe = function (target) {
            if (!target || this._targets.indexOf(target) >= 0) return;
            this._targets.push(target);
            if (this._scheduled) return;
            this._scheduled = true;
            var observer = this;
            Promise.resolve().then(function () {
                observer._scheduled = false;
                if (!observer._targets.length) return;
                var rect = __zero_rect__();
                rect.contentRect = rect;
                var entries = observer._targets.map(function (t) {
                    return { target: t, contentRect: rect, borderBoxSize: [], contentBoxSize: [], devicePixelContentBoxSize: [] };
                });
                try { observer._callback(entries, observer); } catch (e) {}
            });
        };
        ResizeObserver.prototype.unobserve = function (target) {
            var idx = this._targets.indexOf(target);
            if (idx >= 0) this._targets.splice(idx, 1);
        };
        ResizeObserver.prototype.disconnect = function () { this._targets = []; };
        globalThis.IntersectionObserver = IntersectionObserver;
        globalThis.ResizeObserver = ResizeObserver;
        DocumentProto.getElementById = function (id) {
            var handle = __rust_get_element_by_id_in__(this.__handle__, String(id));
            return handle < 0 ? null : __wrap__(handle);
        };
        function __wrap_parsed_document__(handle) {
            if (handle < 0) return null;
            var doc = Object.create(DocumentProto);
            doc.__handle__ = handle;
            Object.defineProperty(doc, 'nodeType', { value: 9, configurable: true });
            Object.defineProperty(doc, 'nodeName', { value: '#document', configurable: true });
            return doc;
        }
        DocumentProto.__flush_write__ = function () {
            if (this.__nocWriteBuffer__ === undefined || this.__nocWriteBuffer__ === '') return;
            var markup = this.__nocWriteBuffer__;
            this.__nocWriteBuffer__ = '';
            if (typeof __rust_document_write_html__ === 'function') {
                __rust_document_write_html__(this.__handle__, markup);
            }
        };
        DocumentProto.open = function () {
            this.__nocWriteBuffer__ = '';
            this.__nocWriteScheduled__ = false;
            if (typeof __rust_document_clear__ === 'function' && this.__handle__ !== undefined) {
                __rust_document_clear__(this.__handle__);
            }
            return this;
        };
        DocumentProto.write = function () {
            var text = '';
            for (var i = 0; i < arguments.length; i++) text += String(arguments[i]);
            if (this.__nocWriteBuffer__ === undefined) this.__nocWriteBuffer__ = '';
            this.__nocWriteBuffer__ += text;
            if (!this.__nocWriteScheduled__) {
                this.__nocWriteScheduled__ = true;
                var doc = this;
                Promise.resolve().then(function () {
                    if (doc.__nocWriteScheduled__) {
                        doc.__nocWriteScheduled__ = false;
                        doc.__flush_write__();
                    }
                });
            }
        };
        DocumentProto.close = function () {
            this.__nocWriteScheduled__ = false;
            this.__flush_write__();
        };
        Object.defineProperty(HTMLIFrameElement.prototype, 'contentDocument', {
            get: function () {
                if (typeof __rust_iframe_document__ !== 'function') return null;
                var frameOrigin = String(this.getAttribute('data-noc-frame-origin') || '');
                if (frameOrigin && typeof location !== 'undefined' && location.origin
                    && frameOrigin !== location.origin) {
                    throw new DOMException(
                        'Blocked a frame with origin ' + frameOrigin
                        + ' from accessing a cross-origin frame.', 'SecurityError'
                    );
                }
                if (!this.__nocContentDocument__) {
                    var handle = __rust_iframe_document__(this.__handle__);
                    this.__nocContentDocument__ = __wrap_parsed_document__(handle);
                }
                return this.__nocContentDocument__;
            },
            configurable: true
        });
        globalThis.__noc_deliver_frame_message__ = function (handle, json) {
            var frames = document.querySelectorAll('iframe');
            for (var i = 0; i < frames.length; i++) {
                if (frames[i].__handle__ !== handle) continue;
                var parsed;
                try { parsed = JSON.parse(json); }
                catch (e) { parsed = { data: json, origin: '*' }; }
                var event = new MessageEvent('message', {
                    data: parsed.data,
                    origin: parsed.origin || '*',
                    source: frames[i].contentWindow
                });
                frames[i].dispatchEvent(event);
                return;
            }
        };
        Object.defineProperty(HTMLIFrameElement.prototype, 'contentWindow', {
            get: function () {
                if (!this.__nocContentWindow__) {
                    var frame = this;
                    var win = Object.create(EventTargetProto);
                    win.frameElement = frame;
                    win.parent = globalThis;
                    win.top = globalThis;
                    win.self = win;
                    win.location = {
                        href: 'about:blank', protocol: 'about:', host: '', hostname: '',
                        pathname: 'blank', search: '', hash: '',
                        assign: function () {}, replace: function () {}, reload: function () {}
                    };
                    Object.defineProperty(win, 'document', {
                        get: function () { return frame.contentDocument; },
                        configurable: true
                    });
                    win.postMessage = function (data, origin) {
                        var event = new MessageEvent('message', {
                            data: data, origin: String(origin || '*'), source: win
                        });
                        Promise.resolve().then(function () { frame.dispatchEvent(event); });
                    };
                    win.focus = function () {};
                    win.blur = function () {};
                    win.close = function () {};
                    this.__nocContentWindow__ = win;
                }
                return this.__nocContentWindow__;
            },
            configurable: true
        });
        Object.defineProperty(HTMLIFrameElement.prototype, 'srcdoc', {
            get: function () { return this.getAttribute('srcdoc') || ''; },
            set: function (value) { this.setAttribute('srcdoc', String(value)); },
            configurable: true
        });
        Object.defineProperty(HTMLAnchorElement.prototype, 'download', {
            get: function () { return this.getAttribute('download') || ''; },
            set: function (value) { this.setAttribute('download', String(value)); },
            configurable: true
        });
        Object.defineProperty(HTMLIFrameElement.prototype, 'sandbox', {
            get: function () {
                var raw = String(this.getAttribute('sandbox') || '');
                var tokens = raw.split(/\s+/).filter(function (token) { return token.length > 0; });
                var list = tokens.slice();
                list.item = function (index) { return this[index] || null; };
                list.contains = function (token) { return tokens.indexOf(String(token)) !== -1; };
                return list;
            },
            configurable: true
        });
        var __iframe_base_set_attribute__ = ElementProto.setAttribute;
        ElementProto.setAttribute = function (name, value) {
            var result = __iframe_base_set_attribute__.call(this, name, value);
            var lower = String(name).toLowerCase();
            if (String(this.tagName || '').toLowerCase() === 'iframe') {
                if (lower === 'srcdoc' && typeof __rust_document_write_html__ === 'function') {
                    __rust_document_clear__(this.__handle__);
                    __rust_document_write_html__(this.__handle__, String(value));
                } else if (lower === 'src' && String(value || '') !== ''
                    && typeof __rust_load_iframe_src__ === 'function') {
                    try {
                        __rust_load_iframe_src__(this.__handle__, new URL(String(value), document.baseURI).href);
                    } catch (e) {}
                }
            }
            return result;
        };
        var __dom_implementation__ = {
            createHTMLDocument: function (title) {
                var handle = __rust_create_html_document__(title === undefined ? '' : String(title));
                return __wrap_parsed_document__(handle);
            },
            createDocument: function (namespace, qualifiedName) {
                var name = String(qualifiedName || 'html').toLowerCase();
                var handle = __rust_create_html_document__('');
                var doc = __wrap_parsed_document__(handle);
                if (name !== 'html' && doc.documentElement) {
                    var root = doc.documentElement;
                    var child = doc.createElement(name);
                    root.replaceChildren(child);
                }
                return doc;
            },
            hasFeature: function () { return false; }
        };
        Object.defineProperty(DocumentProto, 'implementation', {
            get: function () { return __dom_implementation__; },
            configurable: true
        });

        function structuredClone(value) {
            var seen = new Map();
            function clone(v) {
                if (v === null || typeof v !== 'object') return v;
                if (seen.has(v)) return seen.get(v);
                if (v instanceof Date) return new Date(v.getTime());
                if (v instanceof RegExp) return new RegExp(v.source, v.flags);
                if (typeof ArrayBuffer !== 'undefined' && v instanceof ArrayBuffer) return v.slice(0);
                if (ArrayBuffer.isView && ArrayBuffer.isView(v)) return new v.constructor(v);
                if (v instanceof Map) {
                    var m = new Map(); seen.set(v, m);
                    v.forEach(function (val, key) { m.set(clone(key), clone(val)); });
                    return m;
                }
                if (v instanceof Set) {
                    var s = new Set(); seen.set(v, s);
                    v.forEach(function (val) { s.add(clone(val)); });
                    return s;
                }
                if (Array.isArray(v)) {
                    var arr = []; seen.set(v, arr);
                    for (var i = 0; i < v.length; i++) arr[i] = clone(v[i]);
                    return arr;
                }
                var proto = Object.getPrototypeOf(v);
                var obj = Object.create(proto === null ? null : Object.prototype);
                seen.set(v, obj);
                var keys = Object.keys(v);
                for (var k = 0; k < keys.length; k++) obj[keys[k]] = clone(v[keys[k]]);
                return obj;
            }
            return clone(value);
        }
        globalThis.structuredClone = structuredClone;

        try {
            Object.defineProperty(globalThis, '__dom_version__', {
                get: function () { return __rust_document_revision__(); },
                configurable: true
            });
        } catch (e) {}

        var document = __wrap__(__rust_document_root__());
        // Parsed scripts are executed by the pipeline in document order. Mark
        // them so moving/re-inserting their DOM nodes (for example React's
        // Suspense/hydration swap) never re-executes them as runtime scripts.
        try {
            var __parsed_script_nodes__ = document.querySelectorAll('script');
            for (var __psi__ = 0; __psi__ < __parsed_script_nodes__.length; __psi__++) {
                __runtime_scripts_started__[__parsed_script_nodes__[__psi__].__handle__] = true;
            }
        } catch (e) {}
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
            ctx.globals()
                .set($name, Function::new(ctx.clone(), $closure)?)?;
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
                crate::dom::node::NodeKind::Element(element) => {
                    element.tag_name.to_ascii_uppercase()
                }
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
            registry
                .document
                .borrow()
                .text_content(id)
                .unwrap_or_default()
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
            let sibling = registry
                .document
                .borrow()
                .previous_sibling(id)
                .ok()
                .flatten();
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
            let _ = registry
                .document
                .borrow_mut()
                .append_child(parent_id, child_id);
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
            let _ = registry
                .document
                .borrow_mut()
                .remove_child(parent_id, child_id);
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

    native!("__rust_namespace_uri__", {
        let registry = registry.clone();
        move |handle: f64| -> String {
            let Some(id) = registry.node_for(handle as usize) else {
                return String::new();
            };
            registry
                .document
                .borrow()
                .node(id)
                .ok()
                .and_then(|node| match node.kind() {
                    crate::dom::node::NodeKind::Element(element) => Some(element.namespace.clone()),
                    _ => None,
                })
                .unwrap_or_default()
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

    native!("__rust_set_live_value__", {
        let registry = registry.clone();
        move |handle: f64, value: String| {
            let Some(id) = registry.node_for(handle as usize) else {
                return;
            };
            let _ = registry.document.borrow_mut().set_live_value(id, value);
        }
    });

    native!("__rust_ix_register__", {
        let registry = registry.clone();
        move |handle: f64, kind: String, label: String| -> f64 {
            let Some(id) = registry.node_for(handle as usize) else {
                return 0.0;
            };
            registry
                .document
                .borrow_mut()
                .register_interactive(id, &kind, &label)
                .map(|index| index as f64)
                .unwrap_or(0.0)
        }
    });

    native!("__rust_set_live_checked__", {
        let registry = registry.clone();
        move |handle: f64, checked: bool| {
            let Some(id) = registry.node_for(handle as usize) else {
                return;
            };
            let _ = registry.document.borrow_mut().set_live_checked(id, checked);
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
            let _ = registry.document.borrow_mut().remove_attribute(id, &name);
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

    native!("__rust_create_element_ns__", {
        let registry = registry.clone();
        move |namespace: String, tag: String| -> f64 {
            let created = registry
                .document
                .borrow_mut()
                .create_element_ns(&namespace, &tag);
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

    native!("__rust_create_comment__", {
        let registry = registry.clone();
        move |text: String| -> f64 {
            let created = registry.document.borrow_mut().create_comment(&text);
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

    native!("__rust_get_element_by_id_in__", {
        let registry = registry.clone();
        move |handle: f64, id: String| -> f64 {
            let root = registry
                .node_for(handle as usize)
                .unwrap_or_else(|| registry.document.borrow().root());
            let found = find_by_id(&registry.document.borrow(), root, &id);
            match found {
                Some(found_id) => registry.handle_for(found_id) as f64,
                None => -1.0,
            }
        }
    });

    native!("__rust_upload_file_data__", {
        let registry = registry.clone();
        move |handle: f64, path: String| -> String {
            if !upload_command_active() {
                return serde_json::json!({
                    "ok": false, "error": "file selection is only available during a user command"
                })
                .to_string();
            }
            let Some(id) = registry.node_for(handle as usize) else {
                return serde_json::json!({ "ok": false, "error": "unknown control" }).to_string();
            };
            let is_file_input = registry
                .document
                .borrow()
                .node(id)
                .ok()
                .is_some_and(|node| match node.kind() {
                    crate::dom::NodeKind::Element(element) => {
                        element.tag_name == "input"
                            && registry
                                .document
                                .borrow()
                                .get_attribute(id, "type")
                                .ok()
                                .flatten()
                                .unwrap_or_default()
                                .eq_ignore_ascii_case("file")
                    }
                    _ => false,
                });
            if !is_file_input {
                return serde_json::json!({ "ok": false, "error": "control is not a file input" })
                    .to_string();
            }
            let Ok(allowed) = std::env::var("NOC_UPLOAD_DIR") else {
                return serde_json::json!({ "ok": false, "error": "NOC_UPLOAD_DIR is not configured" })
                    .to_string();
            };
            if allowed.trim().is_empty() {
                return serde_json::json!({ "ok": false, "error": "NOC_UPLOAD_DIR is not configured" })
                    .to_string();
            }
            let allowed_root = std::path::PathBuf::from(allowed);
            let Ok(allowed_canonical) = allowed_root.canonicalize() else {
                return serde_json::json!({ "ok": false, "error": "upload directory is unavailable" })
                    .to_string();
            };
            let candidate = if std::path::Path::new(&path).is_absolute() {
                std::path::PathBuf::from(&path)
            } else {
                allowed_root.join(&path)
            };
            let Ok(canonical) = candidate.canonicalize() else {
                return serde_json::json!({ "ok": false, "error": "file is unavailable" })
                    .to_string();
            };
            if !canonical.starts_with(&allowed_canonical) || !canonical.is_file() {
                return serde_json::json!({ "ok": false, "error": "file is outside NOC_UPLOAD_DIR" })
                    .to_string();
            }
            let bytes = match std::fs::read(&canonical) {
                Ok(bytes) if bytes.len() <= 4 * 1024 * 1024 => bytes,
                Ok(_) => {
                    return serde_json::json!({ "ok": false, "error": "file exceeds 4 MiB upload cap" })
                        .to_string();
                }
                Err(error) => {
                    return serde_json::json!({ "ok": false, "error": error.to_string() })
                        .to_string();
                }
            };
            let name = canonical
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("upload.bin")
                .to_string();
            let content_type = guess_upload_type(&name);
            serde_json::json!({
                "ok": true,
                "name": name,
                "type": content_type,
                "data": base64_encode(&bytes)
            })
            .to_string()
        }
    });

    native!("__rust_load_iframe_src__", {
        let registry = registry.clone();
        move |handle: f64, url: String| -> bool {
            let Some(id) = registry.node_for(handle as usize) else {
                return false;
            };
            if crate::security::request_blocked_reason(&url).is_some() {
                return false;
            }
            let markup = if let Some(path) = url.strip_prefix("file://") {
                match std::fs::read_to_string(path) {
                    Ok(text) if text.len() <= 2 * 1024 * 1024 => text,
                    _ => return false,
                }
            } else {
                match crate::http_get_text_cached(crate::shared_blocking_client(), &url) {
                    Ok(text) if text.len() <= 2 * 1024 * 1024 => text,
                    _ => return false,
                }
            };
            let Ok(mut parsed) = crate::dom::parse_html(&markup) else {
                return false;
            };
            let root = parsed.root();
            strip_active_nodes(&mut parsed, root);
            let Some(html) = parsed.document_element() else {
                return false;
            };
            let mut document = registry.document.borrow_mut();
            let children = document
                .children(id)
                .map(|children| children.to_vec())
                .unwrap_or_default();
            for child in children {
                let _ = document.remove_child(id, child);
            }
            let Ok(imported) = document.import_node(&parsed, html, true) else {
                return false;
            };
            document.append_child(id, imported).is_ok()
        }
    });

    native!("__rust_download_link__", {
        move |url: String, suggested_name: String| -> String {
            if !upload_command_active() {
                return serde_json::json!({
                    "ok": false, "error": "downloads are only available during a user command"
                })
                .to_string();
            }
            if let Some(reason) = crate::security::request_blocked_reason(&url) {
                return serde_json::json!({ "ok": false, "error": reason }).to_string();
            }
            let client = crate::shared_blocking_client();
            let Ok(response) = client.get(&url).send() else {
                return serde_json::json!({ "ok": false, "error": "download request failed" })
                    .to_string();
            };
            let headers = response.headers().clone();
            let Ok(raw) = response.bytes() else {
                return serde_json::json!({ "ok": false, "error": "download body failed" })
                    .to_string();
            };
            if raw.len() > 16 * 1024 * 1024 {
                return serde_json::json!({ "ok": false, "error": "download exceeds 16 MiB cap" })
                    .to_string();
            }
            let decoded = match crate::decode_http_content_encoding(&headers, raw.to_vec()) {
                Ok(bytes) => bytes,
                Err(error) => {
                    return serde_json::json!({ "ok": false, "error": error.to_string() })
                        .to_string();
                }
            };
            let disposition = headers
                .get(reqwest::header::CONTENT_DISPOSITION)
                .and_then(|value| value.to_str().ok())
                .and_then(crate::interactive::content_disposition_download_name);
            let url_name = url::Url::parse(&url)
                .ok()
                .and_then(|parsed| {
                    parsed
                        .path_segments()
                        .and_then(|mut segments| segments.next_back().map(str::to_string))
                })
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| "download.bin".to_string());
            let suggested = crate::interactive::sanitize_download_filename(&suggested_name);
            let filename = disposition
                .or(if suggested == "download.bin" {
                    None
                } else {
                    Some(suggested)
                })
                .unwrap_or_else(|| crate::interactive::sanitize_download_filename(&url_name));
            let dir = crate::interactive::downloads_directory();
            match crate::interactive::save_download_to_dir(&dir, &filename, &decoded) {
                Ok(path) => serde_json::json!({
                    "ok": true,
                    "name": filename,
                    "bytes": decoded.len(),
                    "path": path.display().to_string()
                })
                .to_string(),
                Err(error) => {
                    serde_json::json!({ "ok": false, "error": error.to_string() }).to_string()
                }
            }
        }
    });

    native!("__rust_iframe_document__", {
        let registry = registry.clone();
        move |handle: f64| -> f64 {
            let Some(id) = registry.node_for(handle as usize) else {
                return -1.0;
            };
            let mut document = registry.document.borrow_mut();
            let children = document
                .children(id)
                .map(|children| children.to_vec())
                .unwrap_or_default();
            let has_html = children.iter().any(|child| {
                document
                    .node(*child)
                    .ok()
                    .is_some_and(|node| match node.kind() {
                        crate::dom::NodeKind::Element(element) => element.tag_name == "html",
                        _ => false,
                    })
            });
            if !has_html {
                if let Ok(html) = document.create_element("html") {
                    let _ = document.append_child(id, html);
                    if let Ok(head) = document.create_element("head") {
                        let _ = document.append_child(html, head);
                    }
                    if let Ok(body) = document.create_element("body") {
                        let _ = document.append_child(html, body);
                    }
                }
            }
            drop(document);
            registry.handle_for(id) as f64
        }
    });

    native!("__rust_document_clear__", {
        let registry = registry.clone();
        move |handle: f64| {
            let Some(id) = registry.node_for(handle as usize) else {
                return;
            };
            let mut document = registry.document.borrow_mut();
            let children = document
                .children(id)
                .map(|children| children.to_vec())
                .unwrap_or_default();
            for child in children {
                let _ = document.remove_child(id, child);
            }
        }
    });

    native!("__rust_document_write_html__", {
        let registry = registry.clone();
        move |handle: f64, markup: String| -> bool {
            let Ok(mut parsed) = crate::dom::parse_html(&markup) else {
                return false;
            };
            let root = parsed.root();
            strip_active_nodes(&mut parsed, root);
            let Some(html) = parsed.document_element() else {
                return false;
            };
            let Some(target) = registry.node_for(handle as usize) else {
                return false;
            };
            let mut document = registry.document.borrow_mut();
            let Ok(imported) = document.import_node(&parsed, html, true) else {
                return false;
            };
            document.append_child(target, imported).is_ok()
        }
    });

    native!("__rust_parse_html_fragment__", {
        let registry = registry.clone();
        move |html: String| -> f64 {
            let Ok(parsed) = crate::dom::parse_html(&html) else {
                return -1.0;
            };
            let mut document = registry.document.borrow_mut();
            let Ok(fragment) = document.create_document_fragment() else {
                return -1.0;
            };
            if let Some(html_element) = parsed.document_element() {
                if let Ok(imported) = document.import_node(&parsed, html_element, true) {
                    let _ = document.append_child(fragment, imported);
                }
            }
            drop(document);
            registry.handle_for(fragment) as f64
        }
    });

    native!("__rust_create_html_document__", {
        let registry = registry.clone();
        move |title: String| -> f64 {
            let escaped = title
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
            let markup = format!(
                "<!doctype html><html><head><title>{escaped}</title></head><body></body></html>"
            );
            let Ok(parsed) = crate::dom::parse_html(&markup) else {
                return -1.0;
            };
            let mut document = registry.document.borrow_mut();
            let Ok(fragment) = document.create_document_fragment() else {
                return -1.0;
            };
            if let Some(html_element) = parsed.document_element() {
                if let Ok(imported) = document.import_node(&parsed, html_element, true) {
                    let _ = document.append_child(fragment, imported);
                }
            }
            drop(document);
            registry.handle_for(fragment) as f64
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

    fn document_scope(registry: &HandleRegistry, handle: f64) -> NodeId {
        registry
            .node_for(handle as usize)
            .unwrap_or_else(|| registry.document.borrow().root())
    }

    fn find_or_create_tag_in(registry: &HandleRegistry, handle: f64, tag: &str) -> f64 {
        let root = document_scope(registry, handle);
        let existing = find_by_tag(&registry.document.borrow(), root, tag);
        if let Some(found) = existing {
            return registry.handle_for(found) as f64;
        }
        let created = registry.document.borrow_mut().create_element(tag);
        match created {
            Ok(element_id) => {
                let _ = registry
                    .document
                    .borrow_mut()
                    .append_child(root, element_id);
                registry.handle_for(element_id) as f64
            }
            Err(_) => -1.0,
        }
    }

    native!("__rust_body_in__", {
        let registry = registry.clone();
        move |handle: f64| -> f64 { find_or_create_tag_in(&registry, handle, "body") }
    });

    native!("__rust_head_in__", {
        let registry = registry.clone();
        move |handle: f64| -> f64 { find_or_create_tag_in(&registry, handle, "head") }
    });

    native!("__rust_document_element_in__", {
        let registry = registry.clone();
        move |handle: f64| -> f64 { find_or_create_tag_in(&registry, handle, "html") }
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
            let created = registry
                .document
                .borrow_mut()
                .create_shadow_root(host, mode);
            match created {
                Ok(root_id) => registry.handle_for(root_id) as f64,
                Err(_) => -1.0,
            }
        }
    });

    native!("__rust_shadow_host__", {
        let registry = registry.clone();
        move |handle: f64| -> f64 {
            let Some(id) = registry.node_for(handle as usize) else {
                return -1.0;
            };
            let host = registry
                .document
                .borrow()
                .shadow_root_host(id)
                .ok()
                .flatten();
            match host {
                Some(host_id) => registry.handle_for(host_id) as f64,
                None => -1.0,
            }
        }
    });

    native!("__rust_event_path__", {
        let registry = registry.clone();
        move |handle: f64, composed: bool| -> Vec<f64> {
            let Some(mut id) = registry.node_for(handle as usize) else {
                return Vec::new();
            };
            let mut path = Vec::new();
            loop {
                path.push(registry.handle_for(id) as f64);
                let next = {
                    let document = registry.document.borrow();
                    match document.node(id).map(|node| node.kind().clone()) {
                        Ok(crate::dom::node::NodeKind::ShadowRoot(_)) if !composed => None,
                        _ => document.composed_parent(id).ok().flatten(),
                    }
                };
                match next {
                    Some(parent_id) => id = parent_id,
                    None => break,
                }
            }
            path.reverse();
            path
        }
    });

    native!("__rust_set_focus_node__", {
        let registry = registry.clone();
        move |handle: f64| {
            let node = if handle < 0.0 {
                None
            } else {
                registry.node_for(handle as usize)
            };
            let _ = registry.document.borrow_mut().set_focus_node(node);
        }
    });

    native!("__rust_set_hover_node__", {
        let registry = registry.clone();
        move |handle: f64| {
            let node = if handle < 0.0 {
                None
            } else {
                registry.node_for(handle as usize)
            };
            let _ = registry.document.borrow_mut().set_hover_node(node);
        }
    });

    native!("__rust_set_adopted_styles__", {
        let registry = registry.clone();
        move |handle: f64, css: String| {
            let Some(id) = registry.node_for(handle as usize) else {
                return;
            };
            let _ = registry.document.borrow_mut().set_adopted_styles(id, css);
        }
    });

    native!("__rust_all_slots__", {
        let registry = registry.clone();
        move || -> Vec<f64> {
            registry
                .document
                .borrow()
                .all_slot_nodes()
                .into_iter()
                .map(|slot| registry.handle_for(slot) as f64)
                .collect()
        }
    });

    native!("__rust_closed_shadow_ancestor__", {
        let registry = registry.clone();
        move |handle: f64| -> f64 {
            let Some(id) = registry.node_for(handle as usize) else {
                return -1.0;
            };
            registry
                .document
                .borrow()
                .closed_shadow_root_ancestor(id)
                .map(|root| registry.handle_for(root) as f64)
                .unwrap_or(-1.0)
        }
    });

    native!("__rust_retarget__", {
        let registry = registry.clone();
        move |target: f64, current: f64| -> f64 {
            let (Some(target_id), Some(current_id)) = (
                registry.node_for(target as usize),
                registry.node_for(current as usize),
            ) else {
                return -1.0;
            };
            registry
                .document
                .borrow()
                .retarget(target_id, current_id)
                .map(|id| registry.handle_for(id) as f64)
                .unwrap_or(-1.0)
        }
    });

    native!("__rust_assigned_slot__", {
        let registry = registry.clone();
        move |handle: f64| -> f64 {
            let Some(id) = registry.node_for(handle as usize) else {
                return -1.0;
            };
            registry
                .document
                .borrow()
                .assigned_slot(id)
                .map(|slot| registry.handle_for(slot) as f64)
                .unwrap_or(-1.0)
        }
    });

    native!("__rust_slot_assigned_nodes__", {
        let registry = registry.clone();
        move |handle: f64, flatten: bool| -> Vec<f64> {
            let Some(id) = registry.node_for(handle as usize) else {
                return Vec::new();
            };
            let nodes = registry
                .document
                .borrow()
                .assigned_nodes_for_slot(id, flatten)
                .unwrap_or_default();
            nodes
                .into_iter()
                .map(|node| registry.handle_for(node) as f64)
                .collect()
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
            if registry.node_for(handle as usize).is_none() {
                return "{}".to_string();
            }
            let revision = {
                let document = registry.document.borrow();
                let stylesheet = registry.stylesheet.borrow();
                (document.revision(), stylesheet.revision())
            };
            let needs_recompute = registry.computed_styles.borrow().revision != revision;
            if needs_recompute {
                let serialized = {
                    let document = registry.document.borrow();
                    let stylesheet = registry.stylesheet.borrow();
                    let styles = compute_styles(&document, &stylesheet, (1200, 800));
                    let mut serialized = HashMap::with_capacity(styles.len());
                    for (node_id, style) in styles {
                        let style_handle = registry.handle_for(node_id);
                        serialized.insert(
                            style_handle,
                            serde_json::to_string(style.properties())
                                .unwrap_or_else(|_| "{}".to_string()),
                        );
                    }
                    serialized
                };
                *registry.computed_styles.borrow_mut() = ComputedStyleCache {
                    revision,
                    styles: serialized,
                };
            }
            registry
                .computed_styles
                .borrow()
                .styles
                .get(&(handle as usize))
                .cloned()
                .unwrap_or_else(|| "{}".to_string())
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

    native!("__rust_set_outer_html__", {
        let registry = registry.clone();
        move |handle: f64, html: String| -> bool {
            let Some(id) = registry.node_for(handle as usize) else {
                return false;
            };
            let parent = {
                let document = registry.document.borrow();
                document.parent(id).ok().flatten()
            };
            let Some(parent) = parent else {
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
            let children = parsed
                .children(parsed_body)
                .map(|children| children.to_vec())
                .unwrap_or_default();
            let mut document = registry.document.borrow_mut();
            let mut imported = Vec::new();
            for child in children {
                if let Ok(node) = document.import_node(&parsed, child, true) {
                    imported.push(node);
                }
            }
            for node in imported {
                if document.insert_before(parent, node, Some(id)).is_err() {
                    let _ = document.remove_child(parent, node);
                }
            }
            let _ = document.remove_child(parent, id);
            true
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
                "area"
                    | "base"
                    | "br"
                    | "col"
                    | "embed"
                    | "hr"
                    | "img"
                    | "input"
                    | "link"
                    | "meta"
                    | "param"
                    | "source"
                    | "track"
                    | "wbr"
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

fn strip_active_nodes(document: &mut Document, node: NodeId) {
    let children = document
        .children(node)
        .map(|children| children.to_vec())
        .unwrap_or_default();
    for child in children {
        let active = document.node(child).ok().is_some_and(|node| {
            matches!(
                node.kind(),
                crate::dom::NodeKind::Element(element)
                    if matches!(
                        element.tag_name.as_str(),
                        "script" | "style" | "link" | "base" | "meta" | "title" | "template"
                    )
            )
        });
        if active {
            let _ = document.remove_child(node, child);
        } else {
            strip_active_nodes(document, child);
        }
    }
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
    fn js_shadow_slots_and_event_retargeting() {
        let runtime = Runtime::new().expect("runtime");
        let context = Context::full(&runtime).expect("context");
        context
            .with(|ctx| {
                install_dom_bindings_for_html(&ctx, "<html><body></body></html>")
                    .expect("install html");
                let result: String = ctx
                    .eval(
                        r#"
                        const host = document.createElement('div');
                        document.body.appendChild(host);
                        const root = host.attachShadow({ mode: 'open' });
                        root.innerHTML = '<slot name="title"></slot><slot></slot><slot name="empty">fallback</slot>';
                        const namedSlot = root.querySelectorAll('slot')[0];
                        const defaultSlot = root.querySelectorAll('slot')[1];
                        const emptySlot = root.querySelectorAll('slot')[2];
                        const a = document.createElement('span');
                        a.slot = 'title';
                        a.textContent = 'A';
                        host.appendChild(a);
                        const b = document.createElement('span');
                        b.textContent = 'B';
                        host.appendChild(b);
                        const inner = document.createElement('button');
                        inner.textContent = 'in';
                        root.appendChild(inner);
                        const log = [];
                        log.push('slot=' + (a.assignedSlot === namedSlot));
                        log.push('named=' + (namedSlot.assignedNodes()[0] === a));
                        log.push('default=' + (defaultSlot.assignedElements()[0] === b));
                        log.push('empty=' + (emptySlot.assignedNodes().length === 0));
                        log.push('fallback=' + (emptySlot.assignedNodes({ flatten: true })[0].textContent === 'fallback'));
                        root.addEventListener('x', function (e) {
                            log.push('rootTarget=' + (e.target === inner));
                        });
                        host.addEventListener('x', function (e) {
                            log.push('hostTarget=' + (e.target === host));
                        });
                        document.addEventListener('x', function (e) {
                            log.push('docTarget=' + (e.target === host));
                        });
                        const composed = new Event('x', { bubbles: true, composed: true });
                        inner.dispatchEvent(composed);
                        log.push('pathHasHost=' + (composed.composedPath().indexOf(host) >= 0));
                        const localLog = [];
                        host.addEventListener('y', function () { localLog.push('host'); });
                        inner.dispatchEvent(new Event('y', { bubbles: true }));
                        log.push('nonComposed=' + (localLog.length === 0));
                        const closedHost = document.createElement('div');
                        const closed = closedHost.attachShadow({ mode: 'closed' });
                        log.push('closed=' + (closedHost.shadowRoot === null) + '/' + (closed.host === closedHost));
                        log.join('|');
                        "#,
                    )
                    .unwrap_or_else(|error| panic!("{}", crate::qjs_error_string(&ctx, error)));
                assert_eq!(
                    result,
                    "slot=true|named=true|default=true|empty=true|fallback=true|rootTarget=true|hostTarget=true|docTarget=true|pathHasHost=true|nonComposed=true|closed=true/true"
                );
                Ok::<(), rquickjs::Error>(())
            })
            .expect("context");
    }

    #[test]
    fn js_constructable_stylesheets_sync_adopted_styles() {
        let runtime = Runtime::new().expect("runtime");
        let context = Context::full(&runtime).expect("context");
        let shared = context
            .with(|ctx| {
                let shared = install_dom_bindings_for_html(&ctx, "<html><body></body></html>")
                    .expect("install html");
                let result: String = ctx
                    .eval(
                        r#"
                        const docSheet = new CSSStyleSheet();
                        docSheet.replaceSync('p { color: red; }');
                        document.adoptedStyleSheets = [docSheet];
                        const host = document.createElement('div');
                        document.body.appendChild(host);
                        const root = host.attachShadow({ mode: 'open' });
                        const shadowSheet = new CSSStyleSheet();
                        shadowSheet.replaceSync('p { color: blue; }');
                        root.adoptedStyleSheets = [shadowSheet];
                        [
                            docSheet.cssRules.length,
                            docSheet.cssRules[0].cssText,
                            document.adoptedStyleSheets.length,
                            root.adoptedStyleSheets.length
                        ].join('|');
                        "#,
                    )
                    .unwrap_or_else(|error| panic!("{}", crate::qjs_error_string(&ctx, error)));
                assert_eq!(result, "1|p { color: red;}|1|1");
                Ok::<_, rquickjs::Error>(shared)
            })
            .expect("context");
        let document = shared.borrow();
        assert_eq!(
            document.adopted_styles(document.root()),
            Some("p { color: red; }")
        );
        let host = document
            .query_selector(document.root(), "div")
            .unwrap()
            .expect("host");
        let shadow = document.shadow_root_for_host(host).expect("shadow root");
        assert_eq!(document.adopted_styles(shadow), Some("p { color: blue; }"));
    }

    #[test]
    fn js_webgl_and_offscreen_canvas_compat() {
        let runtime = Runtime::new().expect("runtime");
        let context = Context::full(&runtime).expect("context");
        let result: String = context.with(|ctx| {
            install_dom_bindings_for_html(&ctx, "<html><body></body></html>").expect("install");
            ctx.eval::<String, _>(
                r#"
                const c = document.createElement('canvas');
                const gl = c.getContext('webgl2');
                gl.clearColor(0, 0, 0, 1);
                gl.clear(gl.COLOR_BUFFER_BIT);
                const sh = gl.createShader(gl.VERTEX_SHADER);
                gl.shaderSource(sh, 'void main(){}');
                gl.compileShader(sh);
                const program = gl.createProgram();
                gl.attachShader(program, sh);
                gl.linkProgram(program);
                const off = new OffscreenCanvas(32, 16);
                const offgl = off.getContext('webgl');
                [
                    gl instanceof WebGL2RenderingContext,
                    gl.getShaderParameter(sh, gl.COMPILE_STATUS),
                    gl.getProgramParameter(program, gl.LINK_STATUS),
                    gl.getParameter(gl.MAX_TEXTURE_SIZE),
                    gl.checkFramebufferStatus(gl.FRAMEBUFFER),
                    gl.getError(),
                    typeof gl.createVertexArray === 'function',
                    offgl !== null && offgl.canvas === off,
                    c.getContext('webgl') !== null
                ].join('|');
                "#,
            )
            .unwrap_or_else(|error| panic!("{}", crate::qjs_error_string(&ctx, error)))
        });
        assert_eq!(result, "true|true|true|4096|36053|0|true|true|true");
    }

    #[test]
    fn js_iframe_content_document_content_window_and_write() {
        let runtime = Runtime::new().expect("runtime");
        let context = Context::full(&runtime).expect("context");
        let result: String = context.with(|ctx| {
            install_dom_bindings_for_html(
                &ctx,
                "<html><body><iframe id=\"frame\"></iframe></body></html>",
            )
            .expect("install");
            ctx.eval::<String, _>(
                r#"
                var frame = document.getElementById('frame');
                var doc = frame.contentDocument;
                var win = frame.contentWindow;
                var sameDoc = doc === win.document && doc.nodeType === 9;
                var separate = doc.body !== document.body;
                doc.open();
                doc.write('<html><head><title>Frame</title></head><body><p id="x">frame text</p></body></html>');
                doc.close();
                var written = doc.getElementById('x').textContent === 'frame text';
                frame.srcdoc = '<html><body><p id="y">srcdoc text</p></body></html>';
                var srcdoc = frame.contentDocument.getElementById('y').textContent === 'srcdoc text';
                var cached = doc === frame.contentDocument;
                [sameDoc, separate, written, srcdoc, cached].join('|');
                "#,
            )
            .unwrap_or_else(|error| panic!("{}", crate::qjs_error_string(&ctx, error)))
        });
        assert_eq!(result, "true|true|true|true|true");
    }

    #[test]
    fn js_implementation_create_html_document_and_domparser_document() {
        let runtime = Runtime::new().expect("runtime");
        let context = Context::full(&runtime).expect("context");
        let result: String = context.with(|ctx| {
            install_dom_bindings_for_html(
                &ctx,
                "<html><head><title>Main</title></head><body><main>root</main></body></html>",
            )
            .expect("install");
            ctx.eval::<String, _>(
                r#"
                const doc = document.implementation.createHTMLDocument('Sub & Title');
                doc.body.innerHTML = '<p id="inner">inside</p>';
                const parsed = new DOMParser().parseFromString(
                    '<html><head><title>Parsed</title></head><body><p id="p">parsed body</p></body></html>',
                    'text/html'
                );
                [
                    doc.nodeType,
                    doc.nodeName,
                    doc.title,
                    doc.body !== document.body,
                    doc.documentElement.tagName,
                    doc.getElementById('inner').textContent,
                    parsed.title,
                    parsed.body.textContent.trim(),
                    parsed.querySelector('#p').textContent,
                    document.getElementById('inner'),
                    document.body.textContent.trim()
                ].join('|');
                "#,
            )
            .unwrap_or_else(|error| panic!("{}", crate::qjs_error_string(&ctx, error)))
        });
        assert_eq!(
            result,
            "9|#document|Sub & Title|true|HTML|inside|Parsed|parsed body|parsed body||root"
        );
    }

    #[test]
    fn js_document_title_and_collections() {
        let runtime = Runtime::new().expect("runtime");
        let context = Context::full(&runtime).expect("context");
        let result: String = context.with(|ctx| {
            install_dom_bindings_for_html(
                &ctx,
                "<html><head><title>Old</title></head><body><form name='f1'></form><img id='pic'><a href='/x'>x</a><a name='anchor'>a</a></body></html>",
            )
            .expect("install");
            ctx.eval::<String, _>(
                r#"
                document.title = 'New Title';
                [
                    document.title,
                    document.forms.length,
                    document.forms.namedItem('f1') === document.forms[0],
                    document.images.length,
                    document.links.length,
                    document.anchors.length,
                    document.scripts.length
                ].join('|');
                "#,
            )
            .unwrap_or_else(|error| panic!("{}", crate::qjs_error_string(&ctx, error)))
        });
        assert_eq!(result, "New Title|1|true|1|1|1|0");
    }

    #[test]
    fn js_canvas_dialog_media_and_focus_compat() {
        let runtime = Runtime::new().expect("runtime");
        let context = Context::full(&runtime).expect("context");
        let result: String = context.with(|ctx| {
            install_dom_bindings_for_html(&ctx, "<html><body><input id='q'></body></html>")
                .expect("install");
            ctx.eval::<String, _>(
                r#"
                const c = document.createElement('canvas');
                c.width = 123; c.height = 45;
                const ctx2d = c.getContext('2d');
                ctx2d.fillRect(0, 0, 1, 1);
                const d = document.createElement('dialog');
                d.showModal();
                const dialogOpen = d.open;
                d.close('ok');
                const v = document.createElement('video');
                const mediaOk = typeof v.play === 'function' && typeof v.pause === 'function'
                    && v.canPlayType('video/mp4') === '';
                const el = document.getElementById('q');
                const focusPromise = el.requestFullscreen() instanceof Promise;
                [
                    c.width, c.height, ctx2d.canvas === c, ctx2d.measureText('abc').width,
                    c.toDataURL().indexOf('data:image/png') === 0,
                    dialogOpen, d.open, d.returnValue, mediaOk, focusPromise
                ].join('|');
                "#,
            )
            .unwrap_or_else(|error| panic!("{}", crate::qjs_error_string(&ctx, error)))
        });
        assert_eq!(result, "123|45|true|21|true|true|false|ok|true|true");
    }

    #[test]
    fn js_outer_html_setter_and_normalize() {
        let runtime = Runtime::new().expect("runtime");
        let context = Context::full(&runtime).expect("context");
        let result: String = context.with(|ctx| {
            install_dom_bindings_for_html(
                &ctx,
                "<html><body><div id=\"host\"><span>old</span></div></body></html>",
            )
            .expect("install");
            ctx.eval::<String, _>(
                r#"
                    const host = document.getElementById('host');
                    host.outerHTML = '<p>one</p><p>two</p>';
                    const n = document.createElement('div');
                    n.appendChild(document.createTextNode('a'));
                    n.appendChild(document.createTextNode('b'));
                    n.appendChild(document.createTextNode(''));
                    n.normalize();
                    [
                        document.querySelectorAll('p').length,
                        document.body.textContent.trim(),
                        n.childNodes.length,
                        n.textContent
                    ].join('|');
                    "#,
            )
            .unwrap_or_else(|error| panic!("{}", crate::qjs_error_string(&ctx, error)))
        });
        assert_eq!(result, "2|onetwo|1|ab");
    }

    #[test]
    fn js_closed_shadow_composed_path_filters_internals() {
        let runtime = Runtime::new().expect("runtime");
        let context = Context::full(&runtime).expect("context");
        context
            .with(|ctx| {
                install_dom_bindings_for_html(&ctx, "<html><body></body></html>")
                    .expect("install html");
                let result: String = ctx
                    .eval(
                        r#"
                        const host = document.createElement('div');
                        document.body.appendChild(host);
                        const root = host.attachShadow({ mode: 'closed' });
                        const inner = document.createElement('button');
                        root.appendChild(inner);
                        const outside = [];
                        const inside = [];
                        document.addEventListener('z', function (e) {
                            outside.push(e.composedPath().indexOf(inner) === -1);
                            outside.push(e.composedPath().indexOf(host) >= 0);
                        });
                        root.addEventListener('z', function (e) {
                            inside.push(e.composedPath().indexOf(inner) >= 0);
                        });
                        inner.dispatchEvent(new Event('z', { bubbles: true, composed: true }));
                        outside.join(',') + '|' + inside.join(',');
                        "#,
                    )
                    .unwrap_or_else(|error| panic!("{}", crate::qjs_error_string(&ctx, error)));
                assert_eq!(result, "true,true|true");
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
        let shared = context
            .with(|ctx| {
                let shared = install_dom_bindings_for_html(
                    &ctx,
                    "<html><body><div id=\"out\" class=\"a b\"></div><select name=\"choice\"><option value=\"a\" selected>A</option><option value=\"b\">B</option></select><input id=\"q\" value=\"hello\"><input type=\"checkbox\" id=\"c\"></body></html>",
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
                        document.getElementById('c').checked = true;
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
                Ok::<_, rquickjs::Error>(shared)
            })
            .expect("context");
        let document = shared.borrow();
        let q = document
            .query_selector(document.root(), "#q")
            .unwrap()
            .expect("q");
        assert_eq!(document.live_value(q), Some("changed"));
        assert_eq!(
            document.get_attribute(q, "value").unwrap().as_deref(),
            Some("hello")
        );
        let select = document
            .query_selector(document.root(), "select")
            .unwrap()
            .expect("select");
        assert_eq!(document.live_value(select), Some("b"));
        let checkbox = document
            .query_selector(document.root(), "#c")
            .unwrap()
            .expect("checkbox");
        assert_eq!(document.live_checked(checkbox), Some(true));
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
