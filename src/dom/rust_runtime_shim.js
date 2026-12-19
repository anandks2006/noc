// Minimal browser globals for the Rust-DOM pipeline path.
// The DOM itself is installed by src/dom/js_bindings.rs; this file supplies the
// globals that the page pipeline and ordinary scripts expect before fetch/CSS/
// layout integration is complete.

var window = globalThis;
var self = globalThis;
var top = globalThis;
var parent = globalThis;
var frames = globalThis;

var __window_listeners__ = {};
function __window_listener_list__(type) {
    if (!__window_listeners__[type]) __window_listeners__[type] = [];
    return __window_listeners__[type];
}
globalThis.addEventListener = function (type, fn, options) {
    if (!fn) return;
    type = String(type);
    var list = __window_listener_list__(type);
    for (var i = 0; i < list.length; i++) if (list[i].fn === fn) return;
    list.push({ fn: fn, once: !!(options && options.once) });
};
globalThis.removeEventListener = function (type, fn) {
    var list = __window_listener_list__(String(type));
    for (var i = list.length - 1; i >= 0; i--) if (list[i].fn === fn) list.splice(i, 1);
};
globalThis.dispatchEvent = function (event) {
    if (!event || !event.type) return true;
    var list = __window_listener_list__(event.type).slice();
    for (var i = 0; i < list.length; i++) {
        var entry = list[i];
        if (entry.once) {
            var current = __window_listener_list__(event.type);
            var index = current.indexOf(entry);
            if (index >= 0) current.splice(index, 1);
        }
        try { entry.fn.call(globalThis, event); } catch (e) {}
        if (event._stopImmediate) break;
    }
    return !event.defaultPrevented;
};

var location = {
    href: 'https://example.invalid/',
    origin: 'https://example.invalid',
    protocol: 'https:',
    hostname: 'example.invalid',
    host: 'example.invalid',
    port: '',
    pathname: '/',
    search: '',
    hash: '',
    toString: function () { return this.href; }
};

function __resolve_document_url__(value) {
    if (value === undefined || value === null) return '';
    try {
        return new URL(String(value), location.href).href;
    } catch (e) {
        return String(value);
    }
}

function __set_location_base__(href) {
    try {
        var u = new URL(String(href), location.href);
        location.href = u.href;
        location.origin = u.origin;
        location.protocol = u.protocol;
        location.hostname = u.hostname;
        location.host = u.host;
        location.port = u.port;
        location.pathname = u.pathname;
        location.search = u.search;
        location.hash = u.hash;
    } catch (e) {}
}

var navigator = {
    userAgent: 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36 NOC/0.1',
    language: 'en-US',
    languages: ['en-US', 'en'],
    platform: 'Win32',
    onLine: true,
    cookieEnabled: true,
    hardwareConcurrency: 4,
    webdriver: false
};

var __noc_errors__ = [];
function __noc_record_error__(url, message) {
    __noc_errors__.push({ url: String(url || ''), message: String(message || '') });
    if (typeof __console_log__ === 'function') {
        __console_log__('[module error] ' + (url || '') + ': ' + message);
    }
}

var console = {
    log: function () { if (typeof __console_log__ === 'function') __console_log__(Array.prototype.join.call(arguments, ' ')); },
    info: function () { if (typeof __console_log__ === 'function') __console_log__('[info] ' + Array.prototype.join.call(arguments, ' ')); },
    warn: function () { if (typeof __console_log__ === 'function') __console_log__('[warn] ' + Array.prototype.join.call(arguments, ' ')); },
    error: function () { if (typeof __console_log__ === 'function') __console_log__('[error] ' + Array.prototype.join.call(arguments, ' ')); }
};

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
    for (var i = 0; i < __noc_pending_modules__.length; i++) if (!__noc_pending_modules__[i].settled) pending++;
    return pending;
}

function __fire_dom_content_loaded__() {
    try { document.dispatchEvent(new Event('DOMContentLoaded', { bubbles: true })); } catch (e) {}
}
function __fire_load__() {
    try { window.dispatchEvent(new Event('load', { bubbles: false })); } catch (e) {}
}

// URLSearchParams / URL (same implementation as the legacy mock).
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
Object.defineProperties(URL.prototype, {
    href:     { get: function () { return this._href; }, set: function (v) { this._set(String(v), null); } },
    pathname: { get: function () { return this._pathname; } },
    search:   { get: function () { return this._search; } },
    hostname: { get: function () { return this._hostname; } },
    origin:   { get: function () { return this._origin; } },
    protocol: { get: function () { return this._protocol; } },
    host:     { get: function () { return this._host; } },
    port:     { get: function () { return this._port; } },
    hash:     { get: function () { return this._hash; } },
    searchParams: { get: function () { return new URLSearchParams(this._search); } }
});
URL.prototype.toString = function () { return this._href; };
URL.prototype.toJSON = function () { return this._href; };
