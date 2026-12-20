// Browser runtime globals for the Rust-DOM pipeline path.
// The DOM itself is installed by src/dom/js_bindings.rs; this file supplies the
// non-DOM environment the page pipeline and ordinary scripts expect.

var window = globalThis;
var self = globalThis;
var top = globalThis;
var parent = globalThis;
var frames = globalThis;
try {
    if (typeof Window === 'function') Object.setPrototypeOf(globalThis, Window.prototype);
} catch (e) {}

var innerWidth = 1200;
var innerHeight = 800;
var outerWidth = 1200;
var outerHeight = 800;
var devicePixelRatio = 1;
var scrollX = 0;
var scrollY = 0;
var pageXOffset = 0;
var pageYOffset = 0;
var screen = { width: 1200, height: 800, availWidth: 1200, availHeight: 800, colorDepth: 24, pixelDepth: 24 };
var visualViewport = {
    width: 1200, height: 800, scale: 1, offsetLeft: 0, offsetTop: 0, pageLeft: 0, pageTop: 0,
    onresize: null, onscroll: null,
    addEventListener: function () {}, removeEventListener: function () {}, dispatchEvent: function () { return true; }
};

// ── Window events ──────────────────────────────────────────────────────────
var __window_listeners__ = {};
function __window_listener_list__(type) {
    if (!__window_listeners__[type]) __window_listeners__[type] = [];
    return __window_listeners__[type];
}
globalThis.addEventListener = function (type, fn, options) {
    if (!fn) return;
    type = String(type);
    var capture = options === true || !!(options && options.capture);
    var list = __window_listener_list__(type);
    for (var i = 0; i < list.length; i++) {
        if (list[i].fn === fn && list[i].capture === capture) return;
    }
    list.push({ fn: fn, capture: capture, once: !!(options && options.once) });
};
globalThis.removeEventListener = function (type, fn, options) {
    type = String(type);
    var capture = options === true || !!(options && options.capture);
    var list = __window_listener_list__(type);
    for (var i = list.length - 1; i >= 0; i--) {
        if (list[i].fn === fn && list[i].capture === capture) list.splice(i, 1);
    }
};
function __dispatch_window_event__(event) {
    if (!event || !event.type) return true;
    event.target = window;
    event.currentTarget = window;
    event.eventPhase = 2;
    event._stop = false;
    event._stopImmediate = false;
    var inline = window['on' + event.type];
    if (typeof inline === 'function') {
        try { inline.call(window, event); } catch (e) {
            if (typeof console !== 'undefined' && console.error) console.error(e);
        }
    }
    var list = __window_listener_list__(event.type).slice();
    for (var i = 0; i < list.length; i++) {
        var entry = list[i];
        if (entry.once) {
            var current = __window_listener_list__(event.type);
            var index = current.indexOf(entry);
            if (index >= 0) current.splice(index, 1);
        }
        try {
            if (typeof entry.fn === 'function') entry.fn.call(window, event);
            else if (entry.fn && typeof entry.fn.handleEvent === 'function') entry.fn.handleEvent(event);
        } catch (e) {
            if (typeof console !== 'undefined' && console.error) console.error(e);
        }
        if (event._stopImmediate) break;
    }
    event.currentTarget = null;
    event.eventPhase = 0;
    return !event.defaultPrevented;
}
globalThis.dispatchEvent = __dispatch_window_event__;
function __fire_window_event__(type) {
    try { __dispatch_window_event__(new Event(type, { bubbles: false })); } catch (e) {}
}
globalThis.__noc_dispatch_unhandled_rejection__ = function (promise, reason) {
    var listened = false;
    try {
        listened = typeof window.onunhandledrejection === 'function'
            || __window_listener_list__('unhandledrejection').length > 0;
        var event = new PromiseRejectionEvent('unhandledrejection', {
            promise: promise, reason: reason, cancelable: true
        });
        __dispatch_window_event__(event);
    } catch (e) {}
    return listened;
};

// ── URL / URLSearchParams ──────────────────────────────────────────────────
function __usp_decode__(s) {
    s = String(s).replace(/\+/g, ' ');
    try { return decodeURIComponent(s); } catch (e) { return s; }
}
function __usp_encode__(s) {
    return encodeURIComponent(String(s))
        .replace(/[!'()~]/g, function (c) {
            return '%' + c.charCodeAt(0).toString(16).toUpperCase();
        })
        .replace(/%20/g, '+');
}
function URLSearchParams(init) {
    if (!(this instanceof URLSearchParams)) return new URLSearchParams(init);
    this._entries = [];
    if (init === undefined || init === null) return;
    if (init instanceof URLSearchParams) {
        for (var i = 0; i < init._entries.length; i++) {
            this._entries.push([init._entries[i][0], init._entries[i][1]]);
        }
        return;
    }
    if (typeof init === 'string') {
        var text = init;
        if (text.charAt(0) === '?') text = text.slice(1);
        if (!text) return;
        var parts = text.split('&');
        for (var j = 0; j < parts.length; j++) {
            if (!parts[j]) continue;
            var eq = parts[j].indexOf('=');
            var key = eq < 0 ? parts[j] : parts[j].slice(0, eq);
            var val = eq < 0 ? '' : parts[j].slice(eq + 1);
            this._entries.push([__usp_decode__(key), __usp_decode__(val)]);
        }
        return;
    }
    if (typeof init === 'object') {
        var iterator = (typeof Symbol !== 'undefined' && Symbol.iterator && init[Symbol.iterator]);
        if (typeof iterator === 'function') {
            var it = iterator.call(init);
            var step;
            while (!(step = it.next()).done) {
                var pair = step.value;
                if (!pair || pair.length !== 2) {
                    throw new TypeError('URLSearchParams: sequence element is not a pair');
                }
                this.append(pair[0], pair[1]);
            }
            return;
        }
        for (var prop in init) {
            if (Object.prototype.hasOwnProperty.call(init, prop)) {
                this.append(prop, init[prop]);
            }
        }
    }
}
URLSearchParams.prototype.append = function (name, value) {
    this._entries.push([String(name), String(value)]);
};
URLSearchParams.prototype.delete = function (name, value) {
    name = String(name);
    var hasValue = arguments.length > 1;
    var wanted = hasValue ? String(value) : null;
    this._entries = this._entries.filter(function (entry) {
        return !(entry[0] === name && (!hasValue || entry[1] === wanted));
    });
};
URLSearchParams.prototype.get = function (name) {
    name = String(name);
    for (var i = 0; i < this._entries.length; i++) {
        if (this._entries[i][0] === name) return this._entries[i][1];
    }
    return null;
};
URLSearchParams.prototype.getAll = function (name) {
    name = String(name);
    var out = [];
    for (var i = 0; i < this._entries.length; i++) {
        if (this._entries[i][0] === name) out.push(this._entries[i][1]);
    }
    return out;
};
URLSearchParams.prototype.has = function (name, value) {
    name = String(name);
    var hasValue = arguments.length > 1;
    var wanted = hasValue ? String(value) : null;
    for (var i = 0; i < this._entries.length; i++) {
        if (this._entries[i][0] === name && (!hasValue || this._entries[i][1] === wanted)) return true;
    }
    return false;
};
URLSearchParams.prototype.set = function (name, value) {
    name = String(name);
    value = String(value);
    var kept = [];
    var replaced = false;
    for (var i = 0; i < this._entries.length; i++) {
        if (this._entries[i][0] !== name) {
            kept.push(this._entries[i]);
        } else if (!replaced) {
            kept.push([name, value]);
            replaced = true;
        }
    }
    if (!replaced) kept.push([name, value]);
    this._entries = kept;
};
URLSearchParams.prototype.sort = function () {
    var indexed = this._entries.map(function (entry, index) { return { entry: entry, index: index }; });
    indexed.sort(function (a, b) {
        if (a.entry[0] < b.entry[0]) return -1;
        if (a.entry[0] > b.entry[0]) return 1;
        return a.index - b.index;
    });
    this._entries = indexed.map(function (item) { return item.entry; });
};
URLSearchParams.prototype.forEach = function (callback, thisArg) {
    for (var i = 0; i < this._entries.length; i++) {
        callback.call(thisArg, this._entries[i][1], this._entries[i][0], this);
    }
};
URLSearchParams.prototype.entries = function () {
    var pairs = [];
    for (var i = 0; i < this._entries.length; i++) {
        pairs.push([this._entries[i][0], this._entries[i][1]]);
    }
    return pairs[Symbol.iterator]();
};
URLSearchParams.prototype.keys = function () {
    var keys = [];
    for (var i = 0; i < this._entries.length; i++) keys.push(this._entries[i][0]);
    return keys[Symbol.iterator]();
};
URLSearchParams.prototype.values = function () {
    var values = [];
    for (var i = 0; i < this._entries.length; i++) values.push(this._entries[i][1]);
    return values[Symbol.iterator]();
};
if (typeof Symbol !== 'undefined' && Symbol.iterator) {
    URLSearchParams.prototype[Symbol.iterator] = URLSearchParams.prototype.entries;
}
Object.defineProperty(URLSearchParams.prototype, 'size', {
    get: function () { return this._entries.length; }
});
URLSearchParams.prototype.toString = function () {
    var out = [];
    for (var i = 0; i < this._entries.length; i++) {
        out.push(__usp_encode__(this._entries[i][0]) + '=' + __usp_encode__(this._entries[i][1]));
    }
    return out.join('&');
};

function FormData(form) {
    if (!(this instanceof FormData)) return new FormData(form);
    this._entries = [];
    if (!form || form.nodeType !== 1) return;
    var controls = form.elements || [];
    for (var i = 0; i < controls.length; i++) {
        var el = controls[i];
        if (!el || !el.name || el.disabled) continue;
        var tag = String(el.tagName || '').toLowerCase();
        var type = String(el.type || '').toLowerCase();
        if (tag === 'button' || tag === 'fieldset' || tag === 'output') continue;
        if (tag === 'input' && (type === 'submit' || type === 'image' || type === 'reset' || type === 'button')) continue;
        if ((type === 'checkbox' || type === 'radio') && !el.checked) continue;
        if (tag === 'select') {
            var opts = el.options || [];
            for (var oi = 0; oi < opts.length; oi++) {
                if (opts[oi].selected) this.append(el.name, opts[oi].value);
            }
            continue;
        }
        if (tag === 'input' && type === 'file') {
            var files = el.files || [];
            for (var fi = 0; fi < files.length; fi++) this.append(el.name, files[fi]);
            continue;
        }
        this.append(el.name, el.value === undefined || el.value === null ? '' : String(el.value));
    }
}
FormData.prototype.append = function (name, value, filename) {
    var v = value;
    if (typeof Blob !== 'undefined' && value instanceof Blob) {
        if (filename !== undefined) {
            if (typeof File === 'function') v = new File([value], String(filename), { type: value.type });
        } else if (typeof File === 'function' && !(value instanceof File)) {
            v = new File([value], 'blob', { type: value.type });
        }
    } else {
        v = String(value);
    }
    this._entries.push([String(name), v]);
};
FormData.prototype.delete = function (name) {
    name = String(name);
    this._entries = this._entries.filter(function (entry) { return entry[0] !== name; });
};
FormData.prototype.get = function (name) {
    name = String(name);
    for (var i = 0; i < this._entries.length; i++) {
        if (this._entries[i][0] === name) return this._entries[i][1];
    }
    return null;
};
FormData.prototype.getAll = function (name) {
    name = String(name);
    var out = [];
    for (var i = 0; i < this._entries.length; i++) {
        if (this._entries[i][0] === name) out.push(this._entries[i][1]);
    }
    return out;
};
FormData.prototype.has = function (name) {
    name = String(name);
    for (var i = 0; i < this._entries.length; i++) {
        if (this._entries[i][0] === name) return true;
    }
    return false;
};
FormData.prototype.set = function (name, value, filename) {
    name = String(name);
    this.delete(name);
    this.append(name, value, filename);
};
FormData.prototype.forEach = function (callback, thisArg) {
    for (var i = 0; i < this._entries.length; i++) {
        callback.call(thisArg, this._entries[i][1], this._entries[i][0], this);
    }
};
FormData.prototype.entries = function () {
    var pairs = [];
    for (var i = 0; i < this._entries.length; i++) {
        pairs.push([this._entries[i][0], this._entries[i][1]]);
    }
    return pairs[Symbol.iterator]();
};
FormData.prototype.keys = function () {
    var keys = [];
    for (var i = 0; i < this._entries.length; i++) keys.push(this._entries[i][0]);
    return keys[Symbol.iterator]();
};
FormData.prototype.values = function () {
    var values = [];
    for (var i = 0; i < this._entries.length; i++) values.push(this._entries[i][1]);
    return values[Symbol.iterator]();
};
if (typeof Symbol !== 'undefined' && Symbol.iterator) {
    FormData.prototype[Symbol.iterator] = FormData.prototype.entries;
}
globalThis.FormData = FormData;

function DataTransfer() {
    if (!(this instanceof DataTransfer)) return new DataTransfer();
    var files = [];
    var items = {
        add: function (file) { files.push(file); return file; },
        clear: function () { files.length = 0; },
        remove: function (index) { files.splice(Number(index) || 0, 1); },
        get length() { return files.length; }
    };
    this.items = items;
    for (var i = 0; i < 64; i++) {
        (function (index) {
            Object.defineProperty(items, index, {
                get: function () {
                    var f = files[index];
                    return f ? {
                        kind: 'file', type: f.type || '',
                        getAsFile: function () { return f; }
                    } : undefined;
                },
                configurable: true
            });
        })(i);
    }
    Object.defineProperty(this, 'files', {
        get: function () {
            var list = files.slice();
            list.item = function (index) { return this[index] || null; };
            list.namedItem = function (name) {
                for (var j = 0; j < this.length; j++) {
                    if (this[j] && this[j].name === String(name)) return this[j];
                }
                return null;
            };
            return list;
        },
        configurable: true
    });
}
globalThis.DataTransfer = DataTransfer;

function URL(input, base) {
    if (!(this instanceof URL)) return new URL(input, base);
    this._set(String(input), base === undefined || base === null ? null : String(base));
}
URL.prototype._set = function (input, base) {
    var raw = __url_parse__(input, base);
    var obj = JSON.parse(raw);
    if (obj.error) throw new TypeError(obj.error);
    this._href = obj.href;
    this._pathname = obj.pathname;
    this._search = obj.search;
    this._hostname = obj.hostname;
    this._origin = obj.origin;
    this._protocol = obj.protocol;
    this._host = obj.host;
    this._port = obj.port;
    this._hash = obj.hash;
};
URL.prototype._setPart = function (part, value) {
    value = value === undefined || value === null ? '' : String(value);
    if (part === 'pathname') {
        if (value.charAt(0) !== '/') value = '/' + value;
    } else if (part === 'search') {
        if (value === '?') value = '';
        else if (value && value.charAt(0) !== '?') value = '?' + value;
    } else if (part === 'hash') {
        if (value === '#') value = '';
        else if (value && value.charAt(0) !== '#') value = '#' + value;
    } else if (part === 'protocol') {
        if (value && value.charAt(value.length - 1) !== ':') value += ':';
    }
    var protocol = part === 'protocol' ? value : this._protocol;
    var host = this._host;
    if (part === 'host') host = value;
    else if (part === 'hostname') host = value + (this._port ? ':' + this._port : '');
    else if (part === 'port') host = this._hostname + (value ? ':' + value : '');
    var pathname = part === 'pathname' ? value : this._pathname;
    var search = part === 'search' ? value : this._search;
    var hash = part === 'hash' ? value : this._hash;
    this._set(protocol + '//' + host + pathname + search + hash, null);
};
Object.defineProperties(URL.prototype, {
    href:     { get: function () { return this._href; }, set: function (v) { this._set(String(v), null); } },
    pathname: { get: function () { return this._pathname; }, set: function (v) { this._setPart('pathname', v); } },
    search:   { get: function () { return this._search; }, set: function (v) { this._setPart('search', v); } },
    hostname: { get: function () { return this._hostname; }, set: function (v) { this._setPart('hostname', v); } },
    origin:   { get: function () { return this._origin; } },
    protocol: { get: function () { return this._protocol; }, set: function (v) { this._setPart('protocol', v); } },
    host:     { get: function () { return this._host; }, set: function (v) { this._setPart('host', v); } },
    port:     { get: function () { return this._port; }, set: function (v) { this._setPart('port', v); } },
    hash:     { get: function () { return this._hash; }, set: function (v) { this._setPart('hash', v); } },
    searchParams: { get: function () { return new URLSearchParams(this._search); } }
});
URL.prototype.toString = function () { return this._href; };
URL.prototype.toJSON = function () { return this._href; };
URL.createObjectURL = function (object) {
    if (!URL._object_urls) URL._object_urls = {};
    var id = 'blob:noc/' + Math.random().toString(36).slice(2);
    URL._object_urls[id] = object;
    return id;
};
URL.revokeObjectURL = function (url) {
    if (URL._object_urls) delete URL._object_urls[String(url)];
};

// ── Location and history ───────────────────────────────────────────────────
function __blank_location__(href) {
    return {
        href: href,
        origin: 'https://example.invalid',
        protocol: 'https:',
        hostname: 'example.invalid',
        host: 'example.invalid',
        port: '',
        pathname: '/',
        search: '',
        hash: ''
    };
}
var __location_state__ = __blank_location__('https://example.invalid/');
function __apply_location_url__(value) {
    try {
        var u = new URL(String(value), __location_state__.href);
        __location_state__.href = u.href;
        __location_state__.origin = u.origin;
        __location_state__.protocol = u.protocol;
        __location_state__.hostname = u.hostname;
        __location_state__.host = u.host;
        __location_state__.port = u.port;
        __location_state__.pathname = u.pathname;
        __location_state__.search = u.search;
        __location_state__.hash = u.hash;
    } catch (e) {}
}
var __cors_enabled__ = false;
function __set_location_base__(href) {
    __cors_enabled__ = true;
    __apply_location_url__(href);
    __history_state__.entries = [];
    __history_state__.index = 0;
    __history_state__.length = 1;
    __history_state__.state = null;
    __history_ensure__();
}
function __resolve_document_url__(value) {
    if (value === undefined || value === null) return '';
    try {
        return new URL(String(value), location.href).href;
    } catch (e) {
        return String(value);
    }
}

var __history_state__ = { state: null, length: 1, entries: [], index: 0 };
function __history_ensure__() {
    var hs = __history_state__;
    if (!hs.entries.length) {
        hs.entries = [{ state: hs.state, url: __location_state__.href }];
        hs.index = 0;
        hs.length = 1;
    }
}
function __history_update__(state, title, url, replace) {
    var hs = __history_state__;
    __history_ensure__();
    hs.state = state === undefined ? null : state;
    if (url !== undefined && url !== null) {
        try { __apply_location_url__(new URL(String(url), __location_state__.href).href); } catch (e) {}
    }
    var entry = { state: hs.state, url: __location_state__.href };
    if (replace) {
        hs.entries[hs.index] = entry;
    } else {
        hs.entries = hs.entries.slice(0, hs.index + 1);
        hs.entries.push(entry);
        hs.index = hs.entries.length - 1;
    }
    hs.length = hs.entries.length;
}
function __history_go__(delta) {
    var hs = __history_state__;
    __history_ensure__();
    delta = Number(delta);
    if (!isFinite(delta)) return false;
    var target = hs.index + Math.trunc(delta);
    if (target < 0 || target >= hs.entries.length) return false;
    var oldHash = __location_state__.hash;
    hs.index = target;
    hs.state = hs.entries[target].state;
    __apply_location_url__(hs.entries[target].url);
    if (oldHash !== __location_state__.hash) {
        __fire_window_event__('hashchange');
    }
    var pop = new Event('popstate', { bubbles: false });
    pop.state = hs.state;
    try { __dispatch_window_event__(pop); } catch (e) {}
    return true;
}

function __navigate__(value) {
    var before = __location_state__.href;
    var u;
    try {
        u = new URL(String(value), before);
    } catch (e) {
        return;
    }
    var old = new URL(before);
    if (old.protocol === u.protocol && old.host === u.host && old.pathname === u.pathname && old.search === u.search) {
        if (old.hash === u.hash) return;
        __apply_location_url__(u.href);
        __history_update__(__history_state__.state, '', u.href, false);
        var hashEvent = new Event('hashchange', { bubbles: false });
        hashEvent.oldURL = before;
        hashEvent.newURL = u.href;
        try { __dispatch_window_event__(hashEvent); } catch (e) {}
        var pop = new Event('popstate', { bubbles: false });
        pop.state = __history_state__.state;
        try { __dispatch_window_event__(pop); } catch (e) {}
        return;
    }
    if (u.protocol !== 'http:' && u.protocol !== 'https:' && u.protocol !== 'file:'
        && u.protocol !== 'noc-downloads:') {
        if (typeof __console_log__ === 'function') {
            __console_log__('[navigation blocked] unsupported scheme ' + u.protocol);
        }
        return;
    }
    __apply_location_url__(u.href);
    if (typeof __native_navigate__ === 'function') __native_navigate__(u.href);
    __fire_window_event__('navigate');
}

var location = {
    get href() { return __location_state__.href; },
    set href(value) { __navigate__(value); },
    get origin() { return __location_state__.origin; },
    get protocol() { return __location_state__.protocol; },
    get hostname() { return __location_state__.hostname; },
    get host() { return __location_state__.host; },
    get port() { return __location_state__.port; },
    get pathname() { return __location_state__.pathname; },
    get search() { return __location_state__.search; },
    get hash() { return __location_state__.hash; },
    set hash(value) {
        var text = String(value);
        if (text && text.charAt(0) !== '#') text = '#' + text;
        if (text === '#') text = '';
        __navigate__(text);
    },
    assign: function (value) { __navigate__(value); },
    replace: function (value) {
        var before = __location_state__.href;
        try {
            var u = new URL(String(value), before);
            __apply_location_url__(u.href);
            __history_update__(__history_state__.state, '', u.href, true);
            if (typeof __native_navigate__ === 'function') __native_navigate__(u.href);
        } catch (e) {}
    },
    reload: function () { __fire_window_event__('reload'); },
    toString: function () { return this.href; }
};

function History() {}
Object.defineProperties(History.prototype, {
    state: { get: function () { return __history_state__.state; }, configurable: true },
    length: { get: function () { return __history_state__.length; }, configurable: true },
    scrollRestoration: { value: 'auto', writable: true, configurable: true },
    pushState: {
        value: function (state, title, url) { __history_update__(state, title, url, false); },
        writable: true, configurable: true
    },
    replaceState: {
        value: function (state, title, url) { __history_update__(state, title, url, true); },
        writable: true, configurable: true
    },
    go: { value: function (delta) { __history_go__(delta === undefined ? 0 : delta); }, writable: true, configurable: true },
    back: { value: function () { __history_go__(-1); }, writable: true, configurable: true },
    forward: { value: function () { __history_go__(1); }, writable: true, configurable: true }
});
globalThis.History = History;
var history = Object.create(History.prototype);

// ── Environment ────────────────────────────────────────────────────────────
var __noc_user_agent__ = 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/156.0.0.0 Safari/537.36';
var navigator = {
    userAgent: __noc_user_agent__,
    appName: 'Netscape',
    appCodeName: 'Mozilla',
    appVersion: __noc_user_agent__.replace(/^Mozilla\//, ''),
    product: 'Gecko',
    productSub: '20030107',
    vendor: 'Google Inc.',
    vendorSub: '',
    language: 'en-US',
    languages: ['en-US', 'en'],
    platform: 'Win32',
    onLine: true,
    cookieEnabled: true,
    hardwareConcurrency: 4,
    deviceMemory: 8,
    maxTouchPoints: 0,
    pdfViewerEnabled: false,
    plugins: [],
    mimeTypes: [],
    javaEnabled: function () { return false; },
    webdriver: false,
    storage: {
        estimate: function () { return Promise.resolve({ quota: 1073741824, usage: 0 }); },
        persist: function () { return Promise.resolve(false); },
        persisted: function () { return Promise.resolve(false); },
        getDirectory: function () {
            var emptyHandle = {
                kind: 'directory',
                name: '',
                getDirectoryHandle: function (name) {
                    var child = Object.create(emptyHandle);
                    child.name = name === undefined ? '' : String(name);
                    return Promise.resolve(child);
                },
                getFileHandle: function () { return Promise.resolve(null); },
                removeEntry: function () { return Promise.resolve(); },
                queryPermission: function () { return Promise.resolve('denied'); },
                requestPermission: function () { return Promise.resolve('denied'); },
                values: function () { return [][Symbol.iterator](); },
                entries: function () { return [][Symbol.iterator](); },
                keys: function () { return [][Symbol.iterator](); },
                [Symbol.asyncIterator]: function () {
                    return { next: function () { return Promise.resolve({ done: true, value: undefined }); } };
                }
            };
            return Promise.resolve(emptyHandle);
        }
    }
};

var __noc_allowed_origins__ = [];
var __noc_block_private__ = false;
function __host_is_private__(hostname) {
    var host = String(hostname || '').toLowerCase();
    if (host.charAt(0) === '[' && host.charAt(host.length - 1) === ']') {
        host = host.slice(1, -1);
    }
    if (host === 'localhost' || host === '::1' || host === '0:0:0:0:0:0:0:1') return true;
    if (/^127\./.test(host) || /^10\./.test(host) || /^192\.168\./.test(host)) return true;
    if (/^169\.254\./.test(host) || /^172\.(1[6-9]|2\d|3[01])\./.test(host)) return true;
    return false;
}
function __url_blocked_by_policy__(url) {
    var u;
    try { u = new URL(String(url)); } catch (e) { return true; }
    if (u.protocol === 'noc-downloads:') return false;
    if (__noc_block_private__ && __host_is_private__(u.hostname)) return true;
    if (__noc_allowed_origins__.length) {
        if (__noc_allowed_origins__.indexOf('*') !== -1) return false;
        var origin = u.origin;
        if (u.protocol === 'ws:') origin = 'http://' + u.host;
        else if (u.protocol === 'wss:') origin = 'https://' + u.host;
        if (origin === location.origin) return false;
        return __noc_allowed_origins__.indexOf(origin) === -1;
    }
    return false;
}
function __inner_text_from_node__(node) {
    if (!node) return '';
    if (node.nodeType === 3) return node.textContent || '';
    if (node.nodeType !== 1) return '';
    var tag = String(node.tagName || '').toLowerCase();
    if (tag === 'script' || tag === 'style' || tag === 'noscript'
        || tag === 'template' || tag === 'head' || tag === 'title'
        || tag === 'meta' || tag === 'link') return '';
    var out = '';
    var children = node.childNodes;
    for (var i = 0; i < children.length; i++) out += __inner_text_from_node__(children[i]);
    return out;
}
function __read_inner_text__() {
    try { return __inner_text_from_node__(document.body); } catch (e) { return ''; }
}

var __noc_errors__ = [];
function __noc_record_error__(url, message) {
    __noc_errors__.push({ url: String(url || ''), message: String(message || '') });
    if (typeof __console_log__ === 'function') {
        __console_log__('[module error] ' + (url || '') + ': ' + message);
    }
}

var console = {
    log: function () { if (typeof __console_log__ === 'function') __console_log__(Array.prototype.join.call(arguments, ' ')); },
    info: function () { if (typeof __console_log__ === 'function') __console_log__(Array.prototype.join.call(arguments, ' ')); },
    warn: function () { if (typeof __console_log__ === 'function') __console_log__('[warn] ' + Array.prototype.join.call(arguments, ' ')); },
    error: function () { if (typeof __console_log__ === 'function') __console_log__('[error] ' + Array.prototype.join.call(arguments, ' ')); },
    debug: function () { if (typeof __console_log__ === 'function') __console_log__(Array.prototype.join.call(arguments, ' ')); }
};

// ── Timers and scheduling ──────────────────────────────────────────────────
function setTimeout(callback, delay) {
    var extra = Array.prototype.slice.call(arguments, 2);
    var handler = callback;
    if (typeof callback === 'function' && extra.length) {
        handler = function () { return callback.apply(this, extra); };
    }
    return __native_set_timeout__(handler, delay === undefined || delay === null ? 0 : delay);
}
function setInterval(callback, delay) {
    var extra = Array.prototype.slice.call(arguments, 2);
    var handler = callback;
    if (typeof callback === 'function' && extra.length) {
        handler = function () { return callback.apply(this, extra); };
    }
    return __native_set_interval__(handler, delay === undefined || delay === null ? 0 : delay);
}
function requestAnimationFrame(cb) { return setTimeout(cb, 16); }
function cancelAnimationFrame(id) { clearTimeout(id); }
function queueMicrotask(callback) { Promise.resolve().then(function () { callback(); }); }
function requestIdleCallback(callback) {
    return setTimeout(function () {
        callback({ didTimeout: false, timeRemaining: function () { return 50; } });
    }, 1);
}
function cancelIdleCallback(id) { clearTimeout(id); }

var __performance_marks__ = [];
var __perf_time_origin__ = null;
var performance = {
    timeOrigin: Date.now(),
    now: function () { return typeof __perf_now__ === 'function' ? __perf_now__() : Date.now(); },
    mark: function (name, options) {
        var entry = { name: String(name), entryType: 'mark', startTime: performance.now(), duration: 0 };
        if (options && options.detail !== undefined) entry.detail = options.detail;
        __performance_marks__.push(entry);
        return entry;
    },
    measure: function (name, startMark, endMark) { return undefined; },
    clearMarks: function (name) {
        if (name === undefined) __performance_marks__ = [];
        else __performance_marks__ = __performance_marks__.filter(function (m) { return m.name !== String(name); });
    },
    clearMeasures: function () {},
    getEntries: function () { return __performance_marks__.slice(); },
    getEntriesByName: function (name) {
        return __performance_marks__.filter(function (m) { return m.name === String(name); });
    },
    getEntriesByType: function (type) {
        return __performance_marks__.filter(function (m) { return m.entryType === String(type); });
    },
    timing: {
        navigationStart: 0, unloadEventStart: 0, unloadEventEnd: 0,
        redirectStart: 0, redirectEnd: 0, fetchStart: 0,
        domainLookupStart: 0, domainLookupEnd: 0,
        connectStart: 0, connectEnd: 0, secureConnectionStart: 0,
        requestStart: 0, responseStart: 0, responseEnd: 0,
        domLoading: 0, domInteractive: 0, domContentLoadedEventStart: 0,
        domContentLoadedEventEnd: 0, domComplete: 0, loadEventStart: 0, loadEventEnd: 0
    }
};

// ── Storage ────────────────────────────────────────────────────────────────
function __make_local_storage__() {
    var memory = {};
    var hasNative = typeof __storage_get__ === 'function';
    return {
        getItem: function (key) {
            key = String(key);
            if (hasNative) { var value = __storage_get__(key); return value === undefined ? null : value; }
            return Object.prototype.hasOwnProperty.call(memory, key) ? memory[key] : null;
        },
        setItem: function (key, value) {
            key = String(key);
            value = String(value);
            if (hasNative) {
                if (!__storage_set__(key, value)) {
                    var error = new Error('QuotaExceededError: localStorage quota exceeded');
                    error.name = 'QuotaExceededError';
                    throw error;
                }
            } else {
                memory[key] = value;
            }
        },
        removeItem: function (key) {
            key = String(key);
            if (hasNative) __storage_remove__(key);
            else delete memory[key];
        },
        clear: function () {
            if (hasNative) __storage_clear__();
            else memory = {};
        },
        key: function (index) {
            var keys;
            if (hasNative) {
                try { keys = JSON.parse(__storage_keys__()); } catch (e) { keys = []; }
            } else {
                keys = Object.keys(memory);
            }
            index = Number(index);
            return (index >= 0 && index < keys.length && index === Math.floor(index)) ? keys[index] : null;
        },
        get length() {
            if (hasNative) {
                try { return JSON.parse(__storage_keys__()).length; } catch (e) { return 0; }
            }
            return Object.keys(memory).length;
        }
    };
}
var localStorage = __make_local_storage__();
var sessionStorage = __make_local_storage__();

// ── Cookies ────────────────────────────────────────────────────────────────
var __cookies__ = {};
function __cookie_get__() {
    if (typeof __native_cookie_get__ === 'function') {
        try { return String(__native_cookie_get__()); } catch (e) {}
    }
    var now = Date.now();
    var parts = [];
    for (var name in __cookies__) {
        if (!Object.prototype.hasOwnProperty.call(__cookies__, name)) continue;
        var c = __cookies__[name];
        if (c.expiresAt !== null && c.expiresAt <= now) {
            delete __cookies__[name];
            continue;
        }
        parts.push(name + '=' + c.value);
    }
    return parts.join('; ');
}
function __cookie_set__(str) {
    if (typeof __native_cookie_set__ === 'function') {
        try { __native_cookie_set__(String(str)); } catch (e) {}
    }
    var parts = String(str).split(';');
    var first = parts.shift() || '';
    var eq = first.indexOf('=');
    if (eq < 0) return;
    var name = first.slice(0, eq).trim();
    var value = first.slice(eq + 1).trim();
    if (!name) return;
    var expiresAt = null;
    var maxAge = null;
    for (var i = 0; i < parts.length; i++) {
        var attr = parts[i].trim();
        var aeq = attr.indexOf('=');
        if (aeq < 0) continue;
        var key = attr.slice(0, aeq).trim().toLowerCase();
        var val = attr.slice(aeq + 1).trim();
        if (key === 'max-age') {
            var seconds = Number(val);
            if (!isNaN(seconds)) maxAge = seconds;
        } else if (key === 'expires') {
            var when = Date.parse(val);
            if (!isNaN(when)) expiresAt = when;
        }
    }
    if (maxAge !== null) {
        expiresAt = maxAge <= 0 ? 0 : Date.now() + maxAge * 1000;
    }
    if (expiresAt !== null && expiresAt <= Date.now()) {
        delete __cookies__[name];
        return;
    }
    __cookies__[name] = { value: value, expiresAt: expiresAt };
}

// ── Web Workers (page side) ────────────────────────────────────────────────
var __workers__ = {};
function Worker(url, options) {
    if (!(this instanceof Worker)) return new Worker(url, options);
    this.onmessage = null;
    this.onerror = null;
    this.onclose = null;
    this._listeners = {};
    this._closed = false;
    this._id = __native_worker_create__(
        __resolve_document_url__(String(url)),
        !!(options && options.type === 'module')
    );
    __workers__[this._id] = this;
}
Worker.prototype.postMessage = function (value) {
    if (this._closed) return;
    var json;
    try { json = JSON.stringify(value); }
    catch (e) { throw new Error('DataCloneError: ' + e); }
    if (json === undefined) throw new Error('DataCloneError: value is not cloneable');
    __native_worker_post__(this._id, json);
};
Worker.prototype.terminate = function () {
    if (this._closed) return;
    this._closed = true;
    __native_worker_terminate__(this._id);
    delete __workers__[this._id];
};
function __worker_listeners__(worker, type) {
    if (!worker._listeners[type]) worker._listeners[type] = [];
    return worker._listeners[type];
}
Worker.prototype.addEventListener = function (type, fn, options) {
    if (!fn) return;
    type = String(type);
    var list = __worker_listeners__(this, type);
    for (var i = 0; i < list.length; i++) if (list[i].fn === fn) return;
    list.push({ fn: fn, once: !!(options && options.once) });
};
Worker.prototype.removeEventListener = function (type, fn) {
    type = String(type);
    var list = __worker_listeners__(this, type);
    for (var i = list.length - 1; i >= 0; i--) if (list[i].fn === fn) list.splice(i, 1);
};
Worker.prototype.dispatchEvent = function (event) {
    if (!event || !event.type) return true;
    event.target = this;
    event.currentTarget = this;
    var list = __worker_listeners__(this, event.type).slice();
    for (var i = 0; i < list.length; i++) {
        var entry = list[i];
        if (entry.once) {
            var idx = __worker_listeners__(this, event.type).indexOf(entry);
            if (idx >= 0) __worker_listeners__(this, event.type).splice(idx, 1);
        }
        try { entry.fn.call(this, event); } catch (e) {}
    }
    return !event.defaultPrevented;
};
function __noc_worker_deliver__(id, json) {
    var worker = __workers__[id];
    if (!worker) return;
    var data;
    try { data = JSON.parse(json); } catch (e) { data = json; }
    if (worker._swOnReply && data && data.__noc_sw_reply__ !== undefined) {
        worker._swOnReply(data);
        return;
    }
    if (worker._swOnDone && data && data.__noc_sw_done__ !== undefined) {
        var doneCb = worker._swOnDone;
        worker._swOnDone = null;
        doneCb(data);
        return;
    }
    if (data && data.__noc_sw_client_message__ !== undefined) {
        var swEvent = { type: 'message', data: data.__noc_sw_client_message__, target: navigator.serviceWorker, currentTarget: navigator.serviceWorker };
        if (typeof navigator.serviceWorker.onmessage === 'function') {
            try { navigator.serviceWorker.onmessage.call(navigator.serviceWorker, swEvent); } catch (e) {}
        }
        var swListeners = navigator.serviceWorker._listeners && navigator.serviceWorker._listeners.message;
        if (swListeners) {
            for (var sli = 0; sli < swListeners.length; sli++) {
                try { swListeners[sli].call(navigator.serviceWorker, swEvent); } catch (e) {}
            }
        }
        return;
    }
    var event = { type: 'message', data: data, target: worker, currentTarget: worker };
    worker.dispatchEvent(event);
    if (typeof worker.onmessage === 'function') {
        try { worker.onmessage.call(worker, event); }
        catch (e) { if (typeof __console_log__ === 'function') __console_log__('[worker message error] ' + e); }
    }
}
function __noc_worker_error__(id, message) {
    var worker = __workers__[id];
    if (!worker) return;
    var event = {
        type: 'error', message: String(message), target: worker,
        currentTarget: worker, preventDefault: function () {}
    };
    worker.dispatchEvent(event);
    if (typeof worker.onerror === 'function') {
        try { worker.onerror.call(worker, event); }
        catch (e) { if (typeof __console_log__ === 'function') __console_log__('[worker error handler] ' + e); }
    }
}
function __noc_worker_closed__(id) {
    var worker = __workers__[id];
    if (!worker) return;
    worker._closed = true;
    var event = { type: 'close', target: worker, currentTarget: worker };
    worker.dispatchEvent(event);
    if (typeof worker.onclose === 'function') {
        try { worker.onclose.call(worker, event); } catch (e) {}
    }
}

// Service Worker subset: registration, install/activate lifecycle in a worker
// thread, and same-origin GET fetch interception through respondWith().
var __sw_state__ = {
    registration: null,
    nextId: 1,
    pending: {},
    bypass: false,
    readyResolve: null,
    readyPromise: null
};
function __sw_reply_handler__(data) {
    var pending = __sw_state__.pending[data.__noc_sw_reply__];
    if (!pending) return;
    delete __sw_state__.pending[data.__noc_sw_reply__];
    clearTimeout(pending.timer);
    if (data.passthrough) {
        pending.resolve(null);
        return;
    }
    pending.resolve(new Response(data.body || '', {
        status: data.status === undefined ? 200 : data.status,
        headers: data.headers || {},
        url: pending.url
    }));
}
function ServiceWorker(worker, scriptURL, scope) {
    this._worker = worker;
    this.scriptURL = scriptURL;
    this.scope = scope;
    this.state = 'installing';
}
ServiceWorker.prototype.postMessage = function (message) {
    if (this._worker) this._worker.postMessage(message);
};
function ServiceWorkerRegistration(scriptURL, scope, worker) {
    var self = this;
    this.scriptURL = scriptURL;
    this.scope = scope;
    this.installing = null;
    this.waiting = null;
    this.active = null;
    this._worker = worker;
    this._preloadEnabled = false;
    this.navigationPreload = {
        enable: function () { self._preloadEnabled = true; return Promise.resolve(); },
        disable: function () { self._preloadEnabled = false; return Promise.resolve(); },
        getState: function () {
            return Promise.resolve({
                enabled: self._preloadEnabled,
                headerValue: self._preloadEnabled ? 'true' : ''
            });
        }
    };
    this.sync = {
        register: function (tag) {
            if (self._worker) {
                self._worker.postMessage({ __noc_sw_event__: 'sync', tag: String(tag), scope: self.scope, clientUrl: location.href });
            }
            return Promise.resolve();
        },
        getTags: function () { return Promise.resolve([]); }
    };
}
ServiceWorkerRegistration.prototype.unregister = function () {
    try { if (this._worker) this._worker.terminate(); } catch (e) {}
    if (__sw_state__.registration === this) __sw_state__.registration = null;
    try { localStorage.removeItem('__noc_sw_registration__'); } catch (e) {}
    return Promise.resolve(true);
};
ServiceWorkerRegistration.prototype.update = function () { return Promise.resolve(this); };
function __service_worker_register__(url, options) {
    var absolute = __resolve_document_url__(String(url));
    var scope = options && options.scope
        ? __resolve_document_url__(String(options.scope))
        : absolute.replace(/[^/]*$/, '');
    __sw_state__.bypass = true;
    var check;
    try { check = fetch(absolute); } catch (e) { __sw_state__.bypass = false; return Promise.reject(e); }
    __sw_state__.bypass = false;
    return Promise.resolve(check).then(function (resp) {
        if (resp && resp.ok === false) {
            throw new TypeError('ServiceWorker registration failed: HTTP ' + resp.status);
        }
        return resp && resp.text ? resp.text() : '';
    }).then(function () {
        var worker = new Worker(absolute);
        worker._swOnReply = __sw_reply_handler__;
        var registration = new ServiceWorkerRegistration(absolute, scope, worker);
        var sw = new ServiceWorker(worker, absolute, scope);
        registration.installing = sw;
        __sw_state__.registration = registration;
        try {
            localStorage.setItem('__noc_sw_registration__', JSON.stringify({ scriptURL: absolute, scope: scope }));
        } catch (e) {}
        function finishActivate() {
            sw.state = 'activated';
            registration.installing = null;
            registration.active = sw;
            __service_worker_container__.controller = sw;
            if (__sw_state__.readyResolve) {
                var resolve = __sw_state__.readyResolve;
                __sw_state__.readyResolve = null;
                resolve(registration);
            }
        }
        function sendLifecycle(type, next) {
            worker._swOnDone = function () { next(); };
            worker.postMessage({
                __noc_sw_event__: type,
                scope: scope,
                clientUrl: typeof location !== 'undefined' ? location.href : ''
            });
        }
        setTimeout(function () {
            sendLifecycle('install', function () {
                sendLifecycle('activate', finishActivate);
            });
        }, 0);
        return registration;
    });
}
function __service_worker_intercept_fetch__(request) {
    if (__sw_state__.bypass) return null;
    var registration = __sw_state__.registration;
    if (!registration || !registration.active || !registration.active._worker
        || registration.active._worker._closed) return null;
    if (request.method !== 'GET' && request.method !== 'HEAD') return null;
    if (String(request.url).indexOf(registration.scope) !== 0) return null;
    var id = __sw_state__.nextId++;
    var worker = registration.active._worker;
    return new Promise(function (resolve) {
        var timer = setTimeout(function () {
            delete __sw_state__.pending[id];
            resolve(null);
        }, 300);
        __sw_state__.pending[id] = { resolve: resolve, timer: timer, url: request.url };
        worker.postMessage({
            __noc_sw_event__: 'fetch', id: id, url: request.url,
            method: request.method, headers: {}, body: ''
        });
    });
}
var __service_worker_container__ = {
    register: function (url, options) { return __service_worker_register__(url, options); },
    getRegistration: function (scope) {
        var registration = __sw_state__.registration;
        return Promise.resolve(registration && (!scope || registration.scope.indexOf(String(scope)) === 0)
            ? registration : undefined);
    },
    getRegistrations: function () {
        return Promise.resolve(__sw_state__.registration ? [__sw_state__.registration] : []);
    },
    addEventListener: function (type, fn) {
        if (!this._listeners) this._listeners = {};
        if (!this._listeners[type]) this._listeners[type] = [];
        this._listeners[type].push(fn);
    },
    removeEventListener: function (type, fn) {
        var list = this._listeners && this._listeners[type];
        if (!list) return;
        var index = list.indexOf(fn);
        if (index >= 0) list.splice(index, 1);
    },
    onmessage: null,
    controller: null,
    ready: null
};
__sw_state__.readyPromise = new Promise(function (resolve) { __sw_state__.readyResolve = resolve; });
__service_worker_container__.ready = __sw_state__.readyPromise;
if (typeof navigator !== 'undefined') {
    try {
        Object.defineProperty(navigator, 'serviceWorker', {
            value: __service_worker_container__, configurable: true
        });
    } catch (e) { navigator.serviceWorker = __service_worker_container__; }
}
globalThis.ServiceWorker = ServiceWorker;
globalThis.ServiceWorkerRegistration = ServiceWorkerRegistration;
setTimeout(function () {
    try {
        var raw = localStorage.getItem('__noc_sw_registration__');
        if (raw && !__sw_state__.registration) {
            var saved = JSON.parse(raw);
            if (saved && saved.scriptURL) {
                __service_worker_register__(saved.scriptURL, { scope: saved.scope || '/' });
            }
        }
    } catch (e) {}
}, 0);

// ── Computed style / matchMedia ────────────────────────────────────────────
var __BLOCK_TAGS__ = {
    body: 1, div: 1, p: 1, section: 1, article: 1, header: 1, footer: 1,
    main: 1, nav: 1, aside: 1, ul: 1, ol: 1, li: 1, h1: 1, h2: 1, h3: 1,
    h4: 1, h5: 1, h6: 1, form: 1, fieldset: 1, table: 1, thead: 1, tbody: 1,
    tfoot: 1, tr: 1, td: 1, th: 1, blockquote: 1, pre: 1, figure: 1,
    figcaption: 1, address: 1, hr: 1, dl: 1, dt: 1, dd: 1, details: 1,
    summary: 1, dialog: 1
};
var __computed_cache__ = { revision: -1, styles: {} };
function __computed_style__(element) {
    if (!element || element.__handle__ === undefined) {
        return { display: 'inline', visibility: 'visible' };
    }
    var revision = typeof __rust_document_revision__ === 'function'
        ? __rust_document_revision__()
        : -1;
    if (__computed_cache__.revision !== revision) {
        __computed_cache__ = { revision: revision, styles: {} };
    }
    var key = element.__handle__;
    if (!__computed_cache__.styles[key]) {
        var raw = '{}';
        try {
            if (typeof __rust_computed_style_json__ === 'function') {
                raw = __rust_computed_style_json__(key) || '{}';
            }
        } catch (e) { raw = '{}'; }
        var parsed = JSON.parse(raw);
        if (!parsed.display) {
            var tag = String(element.tagName || '').toLowerCase();
            parsed.display = __BLOCK_TAGS__[tag] === 1 ? 'block' : 'inline';
        }
        if (!parsed.visibility) parsed.visibility = 'visible';
        __computed_cache__.styles[key] = parsed;
    }
    return __computed_cache__.styles[key];
}
function __media_query_matches__(query) {
    var q = String(query || '').toLowerCase();
    var width = typeof innerWidth === 'number' ? innerWidth : 1200;
    var min = q.match(/min-width\s*:\s*(\d+(?:\.\d+)?)px/);
    if (min) return width >= parseFloat(min[1]);
    var max = q.match(/max-width\s*:\s*(\d+(?:\.\d+)?)px/);
    if (max) return width <= parseFloat(max[1]);
    if (q.indexOf('prefers-color-scheme: light') >= 0) return true;
    if (q.indexOf('prefers-color-scheme: dark') >= 0) return false;
    if (q.indexOf('prefers-reduced-motion') >= 0) return false;
    if (q.indexOf('(orientation: landscape)') >= 0) return width >= innerHeight;
    if (q.indexOf('(orientation: portrait)') >= 0) return width < innerHeight;
    return false;
}
function matchMedia(query) {
    return {
        matches: __media_query_matches__(query),
        media: String(query),
        onchange: null,
        addListener: function () {},
        removeListener: function () {},
        addEventListener: function () {},
        removeEventListener: function () {},
        dispatchEvent: function () { return true; }
    };
}
function getComputedStyle(element, _pseudoElement) {
    var computed = __computed_style__(element || document.documentElement);
    return new Proxy(computed, {
        get: function (target, prop) {
            if (prop === 'getPropertyValue') {
                return function (name) {
                    var key = String(name).replace(/([A-Z])/g, function (m) { return '-' + m.toLowerCase(); });
                    return target[key] === undefined ? '' : String(target[key]);
                };
            }
            if (prop === 'getPropertyPriority') return function () { return ''; };
            if (prop === 'item') {
                return function (index) { var keys = Object.keys(target); return keys[index] || ''; };
            }
            if (prop === 'length') return Object.keys(target).length;
            if (typeof prop === 'string') {
                var key = prop.replace(/([A-Z])/g, function (m) { return '-' + m.toLowerCase(); });
                if (target[key] !== undefined) return target[key];
                return target[prop] !== undefined && typeof target[prop] !== 'function' ? target[prop] : '';
            }
            return target[prop];
        }
    });
}
window.getComputedStyle = getComputedStyle;

// ── Document environment properties ────────────────────────────────────────
var __ready_state__ = 'loading';
try {
    Object.defineProperty(document, 'readyState', {
        get: function () { return __ready_state__; },
        configurable: true
    });
    Object.defineProperty(document, 'URL', {
        get: function () { return location.href; },
        configurable: true
    });
    Object.defineProperty(document, 'documentURI', {
        get: function () { return location.href; },
        configurable: true
    });
    Object.defineProperty(document, 'baseURI', {
        get: function () {
            var base = document.querySelector('base[href]');
            var href = base ? base.getAttribute('href') : null;
            try { return new URL(href || location.href, location.href).href; } catch (e) { return location.href; }
        },
        configurable: true
    });
    Object.defineProperty(document, 'location', {
        get: function () { return location; },
        set: function (value) { __navigate__(value); },
        configurable: true
    });
    Object.defineProperty(document, 'defaultView', {
        get: function () { return window; },
        configurable: true
    });
    Object.defineProperty(document, 'visibilityState', {
        get: function () { return 'visible'; },
        configurable: true
    });
    Object.defineProperty(document, 'hidden', {
        get: function () { return false; },
        configurable: true
    });
    if (typeof document.hasFocus !== 'function') {
        document.hasFocus = function () { return true; };
    }
    Object.defineProperty(document, 'cookie', {
        get: function () { return __cookie_get__(); },
        set: function (value) { __cookie_set__(value); },
        configurable: true
    });
    ['oninput', 'onchange', 'onclick', 'ondblclick', 'onkeydown', 'onkeyup', 'onkeypress',
     'onsubmit', 'onfocus', 'onblur', 'onload', 'onfocusin', 'onfocusout', 'onmousedown',
     'onmouseup', 'onmousemove', 'onselectionchange'].forEach(function (name) {
        if (!(name in document)) document[name] = null;
        if (!(name in window)) window[name] = null;
    });
    Object.defineProperty(document, 'referrer', { get: function () { return ''; }, configurable: true });
    Object.defineProperty(document, 'characterSet', { get: function () { return 'UTF-8'; }, configurable: true });
    Object.defineProperty(document, 'charset', { get: function () { return 'UTF-8'; }, configurable: true });
    Object.defineProperty(document, 'inputEncoding', { get: function () { return 'UTF-8'; }, configurable: true });
    Object.defineProperty(document, 'compatMode', { get: function () { return 'CSS1Compat'; }, configurable: true });
    Object.defineProperty(document, 'contentType', { get: function () { return 'text/html'; }, configurable: true });
    Object.defineProperty(document, 'designMode', { get: function () { return 'off'; }, set: function () {}, configurable: true });
    Object.defineProperty(document, 'styleSheets', {
        get: function () {
            var sheets = [];
            var nodes = document.querySelectorAll('style,link');
            for (var i = 0; i < nodes.length; i++) {
                var node = nodes[i];
                var tag = String(node.tagName || '').toLowerCase();
                var mediaText = String(node.getAttribute('media') || '').trim();
                var media = {
                    mediaText: mediaText,
                    length: mediaText ? mediaText.split(',').filter(function (part) { return part.trim().length > 0; }).length : 0,
                    item: function (index) { return index === 0 && mediaText ? mediaText : null; }
                };
                if (tag === 'link') {
                    var rel = String(node.getAttribute('rel') || '').toLowerCase().split(/\s+/);
                    if (rel.indexOf('stylesheet') === -1) continue;
                    sheets.push({
                        href: node.href || node.getAttribute('href') || '',
                        ownerNode: node, media: media, disabled: false, type: 'text/css',
                        cssRules: [], rules: []
                    });
                } else {
                    var css = String(node.textContent || '');
                    var rules = [];
                    var parts = css.split('}');
                    for (var r = 0; r < parts.length; r++) {
                        var piece = parts[r].trim();
                        if (!piece) continue;
                        rules.push({ cssText: piece + '}', type: 1 });
                    }
                    rules.item = function (index) { return this[index] || null; };
                    sheets.push({
                        href: null, ownerNode: node, media: media, disabled: false,
                        type: 'text/css', cssRules: rules, rules: rules
                    });
                }
            }
            sheets.item = function (index) { return this[index] || null; };
            return sheets;
        },
        configurable: true
    });
    if (!document.adoptedStyleSheets) document.adoptedStyleSheets = [];
    if (!document.implementation) {
        document.implementation = {
            createHTMLDocument: function (title) {
                var doc = Object.create(Document.prototype);
                doc.__handle__ = __rust_parse_html_fragment__('<html><head></head><body></body></html>');
                Object.defineProperty(doc, 'nodeType', { value: 9, configurable: true });
                if (title !== undefined) doc.title = String(title);
                return doc;
            },
            createDocument: function () { return this.createHTMLDocument(); },
            createDocumentType: function (name, publicId, systemId) {
                return { nodeType: 10, name: String(name || 'html'), publicId: String(publicId || ''), systemId: String(systemId || '') };
            },
            hasFeature: function () { return true; }
        };
    }
    if (!document.fonts) {
        document.fonts = {
            status: 'loaded', ready: Promise.resolve(), _faces: [],
            add: function (font) { this._faces.push(font); return font; },
            delete: function (font) {
                var idx = this._faces.indexOf(font);
                if (idx >= 0) this._faces.splice(idx, 1);
                return idx >= 0;
            },
            clear: function () { this._faces = []; },
            has: function (font) { return this._faces.indexOf(font) >= 0; },
            check: function () { return true; },
            load: function () { return Promise.resolve([]); },
            forEach: function (cb, thisArg) { this._faces.forEach(function (f) { cb.call(thisArg, f, f, this); }, this); },
            entries: function () { return this._faces.map(function (f) { return [f.family, f]; })[Symbol.iterator](); },
            keys: function () { return this._faces.map(function (f) { return f.family; })[Symbol.iterator](); },
            values: function () { return this._faces.slice()[Symbol.iterator](); },
            addEventListener: function () {}, removeEventListener: function () {}
        };
    }
} catch (e) {}

// ── Module and lifecycle hooks ─────────────────────────────────────────────
['onerror', 'onunhandledrejection', 'onmessage', 'onhashchange', 'onpopstate',
 'onresize', 'onscroll', 'onbeforeunload', 'onpagehide', 'onpageshow',
 'onpointerdown', 'onpointerup', 'onpointermove', 'onwheel', 'ontouchstart',
 'oncontextmenu', 'onbeforeinput', 'oncompositionstart', 'oncompositionend',
 'onanimationend', 'ontransitionend'].forEach(function (name) {
    if (!(name in window)) window[name] = null;
});

function FontFace(family, source, descriptors) {
    if (!(this instanceof FontFace)) return new FontFace(family, source, descriptors);
    this.family = String(family);
    this.source = source;
    this.display = (descriptors && descriptors.display) || 'auto';
    this.style = (descriptors && descriptors.style) || 'normal';
    this.weight = (descriptors && descriptors.weight) || 'normal';
    this.stretch = (descriptors && descriptors.stretch) || 'normal';
    this.unicodeRange = (descriptors && descriptors.unicodeRange) || 'U+0-10FFFF';
    this.variant = (descriptors && descriptors.variant) || 'normal';
    this.featureSettings = (descriptors && descriptors.featureSettings) || 'normal';
    this.variationSettings = (descriptors && descriptors.variationSettings) || 'normal';
    this.status = 'unloaded';
    this.loaded = Promise.resolve(this);
}
FontFace.prototype.load = function () {
    this.status = 'loaded';
    this.loaded = Promise.resolve(this);
    return this.loaded;
};
function MessagePort() {
    this.onmessage = null;
    this.onmessageerror = null;
    this._other = null;
    this._listeners = {};
    this._closed = false;
}
function __message_port_listeners__(port, type) {
    if (!port._listeners[type]) port._listeners[type] = [];
    return port._listeners[type];
}
MessagePort.prototype.postMessage = function (data) {
    var other = this._other;
    if (!other || other._closed || this._closed) return;
    var event = { type: 'message', data: data, ports: [], target: other, currentTarget: other };
    setTimeout(function () {
        if (other._closed) return;
        if (typeof other.onmessage === 'function') {
            try { other.onmessage.call(other, event); } catch (e) {
                if (typeof console !== 'undefined' && console.error) console.error(e);
            }
        }
        var list = __message_port_listeners__(other, 'message').slice();
        for (var i = 0; i < list.length; i++) {
            try {
                if (typeof list[i].fn === 'function') list[i].fn.call(other, event);
                else if (list[i].fn && typeof list[i].fn.handleEvent === 'function') list[i].fn.handleEvent(event);
            } catch (e) {}
        }
    }, 0);
};
MessagePort.prototype.start = function () {};
MessagePort.prototype.close = function () { this._closed = true; };
MessagePort.prototype.addEventListener = function (type, fn) {
    if (!fn) return;
    type = String(type);
    var list = __message_port_listeners__(this, type);
    for (var i = 0; i < list.length; i++) if (list[i].fn === fn) return;
    list.push({ fn: fn });
};
MessagePort.prototype.removeEventListener = function (type, fn) {
    type = String(type);
    var list = __message_port_listeners__(this, type);
    for (var i = list.length - 1; i >= 0; i--) if (list[i].fn === fn) list.splice(i, 1);
};
MessagePort.prototype.dispatchEvent = function (event) {
    if (!event || !event.type) return true;
    event.target = this;
    event.currentTarget = this;
    if (typeof this['on' + event.type] === 'function') this['on' + event.type].call(this, event);
    var list = __message_port_listeners__(this, event.type).slice();
    for (var i = 0; i < list.length; i++) {
        try { list[i].fn.call(this, event); } catch (e) {}
    }
    return !event.defaultPrevented;
};
function MessageChannel() {
    this.port1 = new MessagePort();
    this.port2 = new MessagePort();
    this.port1._other = this.port2;
    this.port2._other = this.port1;
}
function XMLHttpRequest() {
    this.readyState = 0;
    this.status = 0;
    this.statusText = '';
    this.response = '';
    this.responseText = '';
    this.responseType = '';
    this.responseURL = '';
    this.onreadystatechange = null;
    this.onload = null;
    this.onerror = null;
    this.ontimeout = null;
    this.onabort = null;
    this._method = 'GET';
    this._url = '';
    this._async = true;
    this._headers = {};
    this._listeners = {};
}
XMLHttpRequest.prototype.open = function (method, url, async) {
    this._method = String(method || 'GET').toUpperCase();
    this._url = String(url);
    this._async = async === undefined ? true : !!async;
    this.readyState = 1;
    if (typeof this.onreadystatechange === 'function') {
        try { this.onreadystatechange(); } catch (e) {}
    }
};
XMLHttpRequest.prototype.setRequestHeader = function (name, value) {
    this._headers[String(name)] = String(value);
};
XMLHttpRequest.prototype.getResponseHeader = function (name) {
    return this._responseHeaders ? this._responseHeaders[String(name).toLowerCase()] || null : null;
};
XMLHttpRequest.prototype.getAllResponseHeaders = function () {
    if (!this._responseHeaders) return '';
    var out = [];
    for (var key in this._responseHeaders) out.push(key + ': ' + this._responseHeaders[key]);
    return out.join('\r\n');
};
XMLHttpRequest.prototype.abort = function () { this.readyState = 0; };
XMLHttpRequest.prototype.addEventListener = function (type, fn) {
    type = String(type);
    if (!this._listeners[type]) this._listeners[type] = [];
    this._listeners[type].push(fn);
};
XMLHttpRequest.prototype.removeEventListener = function (type, fn) {
    var list = this._listeners[String(type)] || [];
    var idx = list.indexOf(fn);
    if (idx >= 0) list.splice(idx, 1);
};
XMLHttpRequest.prototype._dispatch = function (type) {
    var event = { type: type, target: this, currentTarget: this };
    var inline = this['on' + type];
    if (typeof inline === 'function') {
        try { inline.call(this, event); } catch (e) {}
    }
    var list = (this._listeners[type] || []).slice();
    for (var i = 0; i < list.length; i++) {
        try { list[i].call(this, event); } catch (e) {}
    }
};
XMLHttpRequest.prototype.send = function (body) {
    var xhr = this;
    var method = this._method;
    var init = { method: method, headers: this._headers, credentials: 'same-origin' };
    if (method !== 'GET' && method !== 'HEAD' && body !== undefined && body !== null) init.body = body;
    fetch(this._url, init).then(function (response) {
        xhr.status = response.status;
        xhr.statusText = response.statusText || '';
        xhr.responseURL = response.url || xhr._url;
        xhr._responseHeaders = {};
        try {
            response.headers.forEach(function (value, name) { xhr._responseHeaders[name.toLowerCase()] = value; });
        } catch (e) {}
        xhr.readyState = 3;
        if (typeof xhr.onreadystatechange === 'function') {
            try { xhr.onreadystatechange(); } catch (e) {}
        }
        return response.text();
    }).then(function (text) {
        xhr.responseText = text;
        xhr.response = xhr.responseType === 'json' ? JSON.parse(text) : text;
        xhr.readyState = 4;
        if (typeof xhr.onreadystatechange === 'function') {
            try { xhr.onreadystatechange(); } catch (e) {}
        }
        xhr._dispatch('load');
    }).catch(function (error) {
        xhr.readyState = 4;
        xhr._error = error;
        if (typeof xhr.onreadystatechange === 'function') {
            try { xhr.onreadystatechange(); } catch (e) {}
        }
        xhr._dispatch('error');
    });
};
XMLHttpRequest.DONE = 4;
function BroadcastChannel(name) {
    if (!(this instanceof BroadcastChannel)) return new BroadcastChannel(name);
    this.name = String(name);
    this.onmessage = null;
    this.onmessageerror = null;
    this._listeners = {};
    this._closed = false;
}
BroadcastChannel.prototype.postMessage = function (data) {
    if (this._closed) return;
    if (typeof BroadcastChannel._deliver === 'function') BroadcastChannel._deliver(this.name, data, this);
};
BroadcastChannel.prototype.close = function () { this._closed = true; };
BroadcastChannel.prototype.addEventListener = function (type, fn) {
    type = String(type);
    if (!this._listeners[type]) this._listeners[type] = [];
    this._listeners[type].push(fn);
};
BroadcastChannel.prototype.removeEventListener = function (type, fn) {
    var list = this._listeners[String(type)] || [];
    var idx = list.indexOf(fn);
    if (idx >= 0) list.splice(idx, 1);
};
BroadcastChannel.prototype.dispatchEvent = function (event) {
    if (!event) return true;
    if (typeof this['on' + event.type] === 'function') this['on' + event.type].call(this, event);
    var list = (this._listeners[event.type] || []).slice();
    for (var i = 0; i < list.length; i++) list[i].call(this, event);
    return !event.defaultPrevented;
};
if (!window.CSS) {
    window.CSS = {
        supports: function (property, value) {
            if (typeof property === 'string' && /^--/.test(property)) return true;
            if (arguments.length === 1) return true;
            return property !== undefined && value !== undefined;
        },
        escape: function (value) { return String(value).replace(/([^\w-])/g, '\\$1'); },
        registerProperty: function () {},
        highlights: new Map()
    };
}
// CSSOM rule interfaces are used for feature detection by modern web apps.
if (typeof CSSRule === 'undefined') {
    function CSSRule() {}
    globalThis.CSSRule = CSSRule;
    [
        'CSSStyleRule', 'CSSImportRule', 'CSSMediaRule', 'CSSFontFaceRule',
        'CSSPageRule', 'CSSNamespaceRule', 'CSSKeyframesRule', 'CSSKeyframeRule',
        'CSSSupportsRule', 'CSSLayerBlockRule', 'CSSLayerStatementRule',
        'CSSContainerRule', 'CSSPropertyRule', 'CSSScopeRule',
        'CSSStartingStyleRule', 'CSSNestedDeclarations', 'CSSViewTransitionRule',
        'CSSPositionTryRule', 'CSSFunctionRule', 'CSSMarginRule'
    ].forEach(function (name) {
        if (typeof globalThis[name] === 'undefined') {
            function CssRuleSubclass() {}
            CssRuleSubclass.prototype = Object.create(CSSRule.prototype);
            CssRuleSubclass.prototype.constructor = CssRuleSubclass;
            globalThis[name] = CssRuleSubclass;
        }
    });
}
window.scrollX = 0;
window.scrollY = 0;
window.pageXOffset = 0;
window.pageYOffset = 0;
window.scrollTo = function (x, y) {
    if (typeof x === 'object' && x) { window.scrollX = Number(x.left) || 0; window.scrollY = Number(x.top) || 0; }
    else { window.scrollX = Number(x) || 0; window.scrollY = Number(y) || 0; }
    window.pageXOffset = window.scrollX;
    window.pageYOffset = window.scrollY;
};
window.scrollBy = function (x, y) {
    if (typeof x === 'object' && x) window.scrollTo(window.scrollX + (Number(x.left) || 0), window.scrollY + (Number(x.top) || 0));
    else window.scrollTo(window.scrollX + (Number(x) || 0), window.scrollY + (Number(y) || 0));
};
window.scroll = window.scrollTo;
window.reportError = function (error) {
    if (typeof console !== 'undefined' && console.error) {
        console.error('[reportError]', error && error.stack ? error.stack : error);
    }
};
window.open = function () { return null; };
window.close = function () {};
window.focus = function () {};
window.blur = function () {};
window.print = function () {};
window.stop = function () {};
window.find = function () { return false; };

function __audio_param__(value) {
    return {
        value: value === undefined ? 0 : value,
        defaultValue: value === undefined ? 0 : value,
        minValue: -3.4e38, maxValue: 3.4e38,
        setValueAtTime: function (v) { this.value = v; return this; },
        linearRampToValueAtTime: function (v) { this.value = v; return this; },
        exponentialRampToValueAtTime: function (v) { this.value = v; return this; },
        setTargetAtTime: function (v) { this.value = v; return this; },
        cancelScheduledValues: function () { return this; }
    };
}
function __audio_node__(context) {
    var node = {
        context: context, numberOfInputs: 1, numberOfOutputs: 1, channelCount: 2,
        connect: function (target) { return target; }, disconnect: function () {},
        addEventListener: function () {}, removeEventListener: function () {},
        dispatchEvent: function () { return true; }
    };
    return node;
}
if (!globalThis.AudioContext) {
    globalThis.AudioContext = function AudioContext(options) {
        if (!(this instanceof AudioContext)) return new AudioContext(options);
        this.state = 'running';
        this.sampleRate = (options && options.sampleRate) || 44100;
        this.currentTime = 0;
        this.baseLatency = 0;
        this.destination = __audio_node__(this);
        this.listener = {};
        this.resume = function () { this.state = 'running'; return Promise.resolve(); };
        this.suspend = function () { this.state = 'suspended'; return Promise.resolve(); };
        this.close = function () { this.state = 'closed'; return Promise.resolve(); };
        this.decodeAudioData = function () { return Promise.reject(new Error('AudioContext: decodeAudioData unavailable')); };
        this.createGain = function () { var n = __audio_node__(this); n.gain = __audio_param__(1); return n; };
        this.createOscillator = function () {
            var n = __audio_node__(this);
            n.frequency = __audio_param__(440); n.detune = __audio_param__(0);
            n.type = 'sine'; n.start = function () {}; n.stop = function () {};
            return n;
        };
        this.createBufferSource = function () {
            var n = __audio_node__(this);
            n.buffer = null; n.playbackRate = __audio_param__(1); n.loop = false;
            n.start = function () {}; n.stop = function () {};
            return n;
        };
        this.createAnalyser = function () {
            var n = __audio_node__(this);
            n.fftSize = 2048; n.frequencyBinCount = 1024; n.smoothingTimeConstant = 0.8;
            n.getByteFrequencyData = function (array) { if (array && array.fill) array.fill(0); };
            n.getFloatFrequencyData = function (array) { if (array && array.fill) array.fill(-Infinity); };
            n.getByteTimeDomainData = function (array) { if (array && array.fill) array.fill(128); };
            n.getFloatTimeDomainData = function (array) { if (array && array.fill) array.fill(0); };
            return n;
        };
        this.createBiquadFilter = function () {
            var n = __audio_node__(this);
            n.type = 'lowpass'; n.frequency = __audio_param__(350); n.Q = __audio_param__(1);
            n.gain = __audio_param__(0); n.detune = __audio_param__(0);
            return n;
        };
        this.createDynamicsCompressor = function () { return __audio_node__(this); };
        this.createStereoPanner = function () { var n = __audio_node__(this); n.pan = __audio_param__(0); return n; };
        this.createBuffer = function (channels, length, sampleRate) {
            var count = Math.max(1, Number(channels) | 0);
            var data = [];
            for (var i = 0; i < count; i++) data.push(new Float32Array(Math.max(1, Number(length) | 0)));
            return {
                numberOfChannels: count, length: Math.max(1, Number(length) | 0),
                sampleRate: Number(sampleRate) || this.sampleRate, duration: (Number(length) || 1) / (Number(sampleRate) || this.sampleRate),
                getChannelData: function (channel) { return data[channel] || data[0]; },
                copyFromChannel: function () {}, copyToChannel: function () {}
            };
        };
    };
    globalThis.webkitAudioContext = globalThis.AudioContext;
}
if (!globalThis.PeriodicWave) {
    globalThis.PeriodicWave = function PeriodicWave() {};
}

var __noc_pending_modules__ = [];
function __watch_module_promise__(url, promise) {
    var entry = { url: String(url || ''), settled: false, rejected: false };
    __noc_pending_modules__.push(entry);
    Promise.resolve(promise).then(function () { entry.settled = true; }, function (e) {
        entry.settled = true;
        entry.rejected = true;
        __noc_record_error__(url, e && e.message ? e.message : String(e));
    });
}
function __noc_pending_module_count__() {
    var pending = 0;
    for (var i = 0; i < __noc_pending_modules__.length; i++) {
        if (!__noc_pending_modules__[i].settled) pending++;
    }
    return pending;
}

function __enter_script__(src, body) {
    try {
        var scripts = document.querySelectorAll('script');
        for (var i = 0; i < scripts.length; i++) {
            if (src && scripts[i].getAttribute('src') === src) {
                document.currentScript = scripts[i];
                return;
            }
            if (!src && body && scripts[i].textContent === body) {
                document.currentScript = scripts[i];
                return;
            }
        }
    } catch (e) {}
}
function __clear_current_script__() {
    try { document.currentScript = null; } catch (e) {}
}

function __fire_dom_content_loaded__() {
    __ready_state__ = 'interactive';
    try { document.dispatchEvent(new Event('DOMContentLoaded', { bubbles: true })); } catch (e) {}
    __fire_window_event__('DOMContentLoaded');
}
function __fire_load__() {
    __ready_state__ = 'complete';
    try { window.dispatchEvent(new Event('load', { bubbles: false })); } catch (e) {}
}
