// Shared browser-runtime API subset for the Rust-DOM pipeline path.
// Extracted from the legacy JS runtime while the default mock is still in place:
// crypto, structuredClone, AbortController, console, Intl, streams, encoders, Blob/File.
if (typeof DOMException === 'undefined') {
    globalThis.DOMException = function DOMException(message, name) {
        if (!(this instanceof DOMException)) return new DOMException(message, name);
        this.message = message === undefined ? '' : String(message);
        this.name = name === undefined ? 'Error' : String(name);
        this.code = DOMException[this.name] || 0;
        this.stack = new Error(this.message).stack;
    };
    DOMException.prototype = Object.create(Error.prototype);
    DOMException.prototype.constructor = DOMException;
    DOMException.INDEX_SIZE_ERR = 1;
    DOMException.DOMSTRING_SIZE_ERR = 2;
    DOMException.HIERARCHY_REQUEST_ERR = 3;
    DOMException.WRONG_DOCUMENT_ERR = 4;
    DOMException.INVALID_CHARACTER_ERR = 5;
    DOMException.NO_DATA_ALLOWED_ERR = 6;
    DOMException.NO_MODIFICATION_ALLOWED_ERR = 7;
    DOMException.NOT_FOUND_ERR = 8;
    DOMException.NOT_SUPPORTED_ERR = 9;
    DOMException.INUSE_ATTRIBUTE_ERR = 10;
    DOMException.INVALID_STATE_ERR = 11;
    DOMException.SYNTAX_ERR = 12;
    DOMException.INVALID_MODIFICATION_ERR = 13;
    DOMException.NAMESPACE_ERR = 14;
    DOMException.INVALID_ACCESS_ERR = 15;
    DOMException.VALIDATION_ERR = 16;
    DOMException.TYPE_MISMATCH_ERR = 17;
    DOMException.SECURITY_ERR = 18;
    DOMException.NETWORK_ERR = 19;
    DOMException.ABORT_ERR = 20;
    DOMException.URL_MISMATCH_ERR = 21;
    DOMException.QUOTA_EXCEEDED_ERR = 22;
    DOMException.TIMEOUT_ERR = 23;
    DOMException.INVALID_NODE_TYPE_ERR = 24;
    DOMException.DATA_CLONE_ERR = 25;
}
function __crypto_error__(name, message) {
    var e = new Error(message);
    e.name = name;
    return e;
}
function __crypto_bytes__(input) {
    if (typeof input === 'string') return Array.prototype.slice.call(__encode_utf8__(input));
    var view = __to_byte_view__(input);
    if (!view) return [];
    var out = [];
    for (var i = 0; i < view.length; i++) out.push(view[i] & 0xFF);
    return out;
}
function CryptoKey(id, type, extractable, algorithm, usages) {
    if (!(this instanceof CryptoKey)) return new CryptoKey(id, type, extractable, algorithm, usages);
    this._id = id;
    this.type = type;
    this.extractable = !!extractable;
    this.algorithm = algorithm;
    this.usages = usages || [];
}
function __crypto_hash_name__(algorithm) {
    var hash = algorithm && algorithm.hash;
    if (typeof hash === 'string') return hash.toUpperCase();
    return hash && hash.name ? String(hash.name).toUpperCase() : 'SHA-256';
}
function __crypto_check_key__(key, type, usage) {
    if (!(key instanceof CryptoKey)) throw __crypto_error__('TypeError', 'key is not a CryptoKey');
    if (key.type !== type) throw __crypto_error__('InvalidAccessError', 'key type mismatch');
    if (key.usages.indexOf(usage) === -1) throw __crypto_error__('InvalidAccessError', 'key usage not allowed');
}
function __crypto_result_bytes__(raw) {
    var obj = JSON.parse(raw);
    if (obj.error) throw __crypto_error__(obj.error.name, obj.error.message);
    return new Uint8Array(obj.bytes).buffer;
}
var crypto = {
    randomUUID: function () { return '00000000-0000-4000-8000-000000000000'; },
    getRandomValues: function (a) { return a; },
    subtle: {
        generateKey: function (algorithm, extractable, usages) {
            return new Promise(function (resolve, reject) {
                try {
                    var name = algorithm && algorithm.name ? String(algorithm.name).toUpperCase() : '';
                    var curve = algorithm && algorithm.namedCurve ? String(algorithm.namedCurve).toUpperCase() : '';
                    if (name !== 'ECDSA' || curve !== 'P-256') {
                        reject(__crypto_error__('NotSupportedError', 'only ECDSA P-256 is supported'));
                        return;
                    }
                    var raw = __crypto_generate_ecdsa__(!!extractable, JSON.stringify(usages || []));
                    var obj = JSON.parse(raw);
                    if (obj.error) throw __crypto_error__(obj.error.name, obj.error.message);
                    var alg = { name: 'ECDSA', namedCurve: 'P-256' };
                    var privUsages = (usages || []).filter(function (u) { return u === 'sign'; });
                    var pubUsages = (usages || []).filter(function (u) { return u === 'verify'; });
                    resolve({
                        privateKey: new CryptoKey(obj.privateId, 'private', !!extractable, alg, privUsages),
                        publicKey: new CryptoKey(obj.publicId, 'public', !!extractable, alg, pubUsages)
                    });
                } catch (e) { reject(e); }
            });
        },
        sign: function (algorithm, key, data) {
            return new Promise(function (resolve, reject) {
                try {
                    if (__crypto_hash_name__(algorithm) !== 'SHA-256') {
                        reject(__crypto_error__('NotSupportedError', 'only SHA-256 is supported'));
                        return;
                    }
                    __crypto_check_key__(key, 'private', 'sign');
                    var raw = __crypto_sign__(key._id, JSON.stringify(__crypto_bytes__(data)));
                    resolve(__crypto_result_bytes__(raw));
                } catch (e) { reject(e); }
            });
        },
        verify: function (algorithm, key, signature, data) {
            return new Promise(function (resolve, reject) {
                try {
                    if (__crypto_hash_name__(algorithm) !== 'SHA-256') {
                        reject(__crypto_error__('NotSupportedError', 'only SHA-256 is supported'));
                        return;
                    }
                    __crypto_check_key__(key, 'public', 'verify');
                    var raw = __crypto_verify__(
                        key._id,
                        JSON.stringify(__crypto_bytes__(signature)),
                        JSON.stringify(__crypto_bytes__(data))
                    );
                    var obj = JSON.parse(raw);
                    if (obj.error) throw __crypto_error__(obj.error.name, obj.error.message);
                    resolve(!!obj.ok);
                } catch (e) { reject(e); }
            });
        },
        digest: function (algorithm, data) {
            return new Promise(function (resolve, reject) {
                try {
                    var name = typeof algorithm === 'string'
                        ? algorithm.toUpperCase()
                        : (algorithm && algorithm.name ? String(algorithm.name).toUpperCase() : '');
                    if (name !== 'SHA-256') {
                        reject(__crypto_error__('NotSupportedError', 'only SHA-256 is supported'));
                        return;
                    }
                    var raw = __crypto_digest__(JSON.stringify(__crypto_bytes__(data)));
                    resolve(__crypto_result_bytes__(raw));
                } catch (e) { reject(e); }
            });
        },
        exportKey: function (format, key) {
            return new Promise(function (resolve, reject) {
                try {
                    if (!(key instanceof CryptoKey)) {
                        reject(__crypto_error__('TypeError', 'key is not a CryptoKey'));
                        return;
                    }
                    var raw = __crypto_export__(key._id, key.extractable, String(format));
                    var obj = JSON.parse(raw);
                    if (obj.error) throw __crypto_error__(obj.error.name, obj.error.message);
                    reject(__crypto_error__('NotSupportedError', 'exportKey is not implemented'));
                } catch (e) { reject(e); }
            });
        }
    }
};

function structuredClone(value, _options) {
    var seen = [];
    function clone(v) {
        if (v === null || typeof v !== 'object') return v;
        for (var s = 0; s < seen.length; s++) {
            if (seen[s].src === v) return seen[s].dst;
        }
        var out;
        var isView = (typeof ArrayBuffer !== 'undefined' && typeof ArrayBuffer.isView === 'function' && ArrayBuffer.isView(v));
        if (v instanceof Date) {
            out = new Date(v.getTime());
        } else if (v instanceof RegExp) {
            out = new RegExp(v.source, v.flags || '');
        } else if (typeof ArrayBuffer !== 'undefined' && v instanceof ArrayBuffer) {
            out = v.slice(0);
        } else if (isView) {
            if (typeof DataView !== 'undefined' && v instanceof DataView) {
                out = new DataView(v.buffer.slice(v.byteOffset, v.byteOffset + v.byteLength));
            } else {
                out = new v.constructor(v);
            }
        } else if (Array.isArray(v)) {
            out = [];
        } else if (typeof Map !== 'undefined' && v instanceof Map) {
            out = new Map();
        } else if (typeof Set !== 'undefined' && v instanceof Set) {
            out = new Set();
        } else {
            out = Object.create(Object.getPrototypeOf(v));
        }
        seen.push({ src: v, dst: out });
        if (Array.isArray(v)) {
            for (var i = 0; i < v.length; i++) out[i] = clone(v[i]);
        } else if (typeof Map !== 'undefined' && v instanceof Map) {
            v.forEach(function (val, key) { out.set(clone(key), clone(val)); });
        } else if (typeof Set !== 'undefined' && v instanceof Set) {
            v.forEach(function (val) { out.add(clone(val)); });
        } else if (!(v instanceof Date) && !(v instanceof RegExp) && !isView &&
                   !(typeof ArrayBuffer !== 'undefined' && v instanceof ArrayBuffer)) {
            for (var key in v) {
                if (Object.prototype.hasOwnProperty.call(v, key)) out[key] = clone(v[key]);
            }
        }
        return out;
    }
    return clone(value);
}

function __abort_error__(reason) {
    if (reason !== undefined) return reason;
    var e = new Error('The operation was aborted.');
    e.name = 'AbortError';
    return e;
}

function AbortSignal() {
    if (!(this instanceof AbortSignal)) return new AbortSignal();
    this.aborted = false;
    this.reason = undefined;
    this.onabort = null;
    this._listeners = { abort: [] };
}
AbortSignal.prototype.addEventListener = function (type, fn) {
    type = String(type);
    if (!this._listeners[type]) this._listeners[type] = [];
    this._listeners[type].push(fn);
};
AbortSignal.prototype.removeEventListener = function (type, fn) {
    type = String(type);
    var list = this._listeners[type];
    if (list) this._listeners[type] = list.filter(function (f) { return f !== fn; });
};
AbortSignal.prototype.dispatchEvent = function (event) {
    var type = event && event.type;
    var list = this._listeners[type] || [];
    for (var i = 0; i < list.length; i++) list[i].call(this, event);
    return true;
};
AbortSignal.prototype.throwIfAborted = function () {
    if (this.aborted) throw this.reason;
};
AbortSignal.abort = function (reason) {
    var controller = new AbortController();
    controller.abort(reason);
    return controller.signal;
};
AbortSignal.timeout = function (ms) {
    var controller = new AbortController();
    setTimeout(function () { controller.abort(__abort_error__('TimeoutError')); }, Number(ms) || 0);
    return controller.signal;
};
AbortSignal.any = function (signals) {
    var controller = new AbortController();
    for (var i = 0; i < signals.length; i++) {
        var sig = signals[i];
        if (sig.aborted) { controller.abort(sig.reason); break; }
        (function (s) {
            s.addEventListener('abort', function () { controller.abort(s.reason); });
        })(sig);
    }
    return controller.signal;
};

function AbortController() {
    if (!(this instanceof AbortController)) return new AbortController();
    this.signal = new AbortSignal();
}
AbortController.prototype.abort = function (reason) {
    var signal = this.signal;
    if (signal.aborted) return;
    signal.aborted = true;
    signal.reason = __abort_error__(reason);
    if (typeof signal.onabort === 'function') signal.onabort.call(signal, { type: 'abort', target: signal });
    var list = signal._listeners.abort || [];
    for (var i = 0; i < list.length; i++) list[i].call(signal, { type: 'abort', target: signal });
};

function __console_format_args__(args) {
    var parts = [];
    for (var i = 0; i < args.length; i++) {
        var arg = args[i];
        if (arg && typeof arg === 'object' && typeof arg.stack === 'string') {
            var text = String(arg) + '\n' + arg.stack;
            if (arg.errors && typeof arg.errors.length === 'number') {
                for (var j = 0; j < arg.errors.length; j++) {
                    var inner = arg.errors[j];
                    text += '\n[cause ' + (j + 1) + '] ' + String(inner)
                        + (inner && inner.stack ? '\n' + inner.stack : '');
                }
            } else if (arg.cause) {
                text += '\n[cause] ' + String(arg.cause)
                    + (arg.cause.stack ? '\n' + arg.cause.stack : '');
            }
            parts.push(text);
        } else {
            try { parts.push(String(arg)); }
            catch (e) { parts.push('<unprintable>'); }
        }
    }
    return parts.join(' ');
}
var console = {
    log:   function() { __console_log__(__console_format_args__(arguments)); },
    info:  function() { __console_log__('[info] '  + __console_format_args__(arguments)); },
    debug: function() { __console_log__('[debug] ' + __console_format_args__(arguments)); },
    error: function() { __console_log__('[error] ' + __console_format_args__(arguments)); },
    warn:  function() { __console_log__('[warn] '  + __console_format_args__(arguments)); }
};

// Minimal Performance API:
//   performance.now()      -> monotonic milliseconds from the Rust `Instant` bridge
//   performance.mark(name) -> records {name, startTime} only; it deliberately has
//                             no real User Timing / navigation-timing semantics.
var __performance_measures__ = [];
var __performance_resources__ = [];
var __performance_navigation__ = null;
function __performance_navigation_entry__() {
    if (__performance_navigation__ === null) {
        var entry = {
            name: String(location.href),
            entryType: 'navigation',
            startTime: 0,
            duration: performance.now(),
            initiatorType: 'navigation',
            type: 'navigate',
            redirectCount: 0,
            nextHopProtocol: 'h2',
            workerStart: 0,
            redirectStart: 0,
            redirectEnd: 0,
            fetchStart: 0,
            domainLookupStart: 0,
            domainLookupEnd: 0,
            connectStart: 0,
            connectEnd: 0,
            secureConnectionStart: 0,
            requestStart: 0,
            responseStart: 0,
            responseEnd: 0,
            domLoading: 0,
            domInteractive: 0,
            domContentLoadedEventStart: 0,
            domContentLoadedEventEnd: 0,
            domComplete: 0,
            loadEventStart: 0,
            loadEventEnd: 0,
            transferSize: 0,
            encodedBodySize: 0,
            decodedBodySize: 0,
            responseStatus: 200,
            serverTiming: []
        };
        try { Object.defineProperty(entry, 'toJSON', { value: function () { return entry; }, enumerable: false }); } catch (e) {}
        __performance_navigation__ = entry;
    }
    return __performance_navigation__;
}
function __perf_record_resource__(name, initiatorType, options) {
    options = options || {};
    var start = options.startTime === undefined ? performance.now() : options.startTime;
    var duration = options.duration === undefined ? 0 : options.duration;
    var entry = {
        name: String(name || ''),
        entryType: 'resource',
        startTime: start,
        duration: duration,
        initiatorType: String(initiatorType || 'other'),
        nextHopProtocol: 'h2',
        workerStart: 0,
        redirectStart: 0,
        redirectEnd: 0,
        fetchStart: start,
        domainLookupStart: start,
        domainLookupEnd: start,
        connectStart: start,
        connectEnd: start,
        secureConnectionStart: start,
        requestStart: start,
        responseStart: start + duration,
        responseEnd: start + duration,
        transferSize: options.transferSize === undefined ? 0 : options.transferSize,
        encodedBodySize: options.encodedBodySize === undefined ? 0 : options.encodedBodySize,
        decodedBodySize: options.decodedBodySize === undefined ? 0 : options.decodedBodySize,
        responseStatus: options.responseStatus === undefined ? 200 : options.responseStatus,
        deliveryType: '',
        serverTiming: []
    };
    __performance_resources__.push(entry);
    return entry;
}
var performance = {
    get timeOrigin() {
        if (__perf_time_origin__ === null) {
            __perf_time_origin__ = Date.now() - performance.now();
        }
        return __perf_time_origin__;
    },
    now: function () { return __perf_now__(); },
    mark: function (name, options) {
        var entry = {
            name: String(name),
            entryType: 'mark',
            startTime: performance.now(),
            duration: 0
        };
        if (options && options.detail !== undefined) entry.detail = options.detail;
        __performance_marks__.push(entry);
        return entry;
    },
    getEntriesByName: function (name, type) {
        name = String(name);
        var out = [];
        if (!type || type === 'mark') out = out.concat(__performance_marks__.filter(function (m) { return m.name === name; }));
        if (!type || type === 'measure') out = out.concat(__performance_measures__.filter(function (m) { return m.name === name; }));
        if (!type || type === 'resource') out = out.concat(__performance_resources__.filter(function (m) { return m.name === name; }));
        if (!type || type === 'navigation') {
            var nav = __performance_navigation_entry__();
            if (nav.name === name) out.push(nav);
        }
        return out;
    },
    getEntriesByType: function (type) {
        type = String(type);
        if (type === 'mark') return __performance_marks__.slice();
        if (type === 'measure') return __performance_measures__.slice();
        if (type === 'resource') return __performance_resources__.slice();
        if (type === 'navigation') return [__performance_navigation_entry__()];
        return [];
    },
    getEntries: function () {
        return __performance_marks__.slice()
            .concat(__performance_measures__)
            .concat(__performance_resources__)
            .concat([__performance_navigation_entry__()]);
    },
    measure: function (name, startMark, endMark) {
        var entry = { name: String(name), entryType: 'measure', startTime: performance.now(), duration: 0 };
        __performance_measures__.push(entry);
        return entry;
    },
    clearMeasures: function (name) {
        if (name === undefined) { __performance_measures__ = []; }
        else { __performance_measures__ = __performance_measures__.filter(function (m) { return m.name !== String(name); }); }
    },
    clearResourceTimings: function () { __performance_resources__ = []; },
    setResourceTimingBufferSize: function () {},
    clearMarks: function (name) {
        if (name === undefined) { __performance_marks__ = []; }
        else { __performance_marks__ = __performance_marks__.filter(function (m) { return m.name !== String(name); }); }
    },
    // Static zero-valued Navigation Timing. The observed caller (YouTube's
    // ytcsi) reads responseStart only for client-side instrumentation ticks, so
    // real navigation timestamps are not required for correctness.
    timing: {
        navigationStart: 0, unloadEventStart: 0, unloadEventEnd: 0,
        redirectStart: 0, redirectEnd: 0, fetchStart: 0,
        domainLookupStart: 0, domainLookupEnd: 0,
        connectStart: 0, connectEnd: 0, secureConnectionStart: 0,
        requestStart: 0, responseStart: 0, responseEnd: 0,
        domLoading: 0, domInteractive: 0,
        domContentLoadedEventStart: 0, domContentLoadedEventEnd: 0,
        domComplete: 0, loadEventStart: 0, loadEventEnd: 0
    }
};

// â”€â”€ Minimal Intl (not ICU-correct; English-centric fallbacks) â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€
var __MONTHS_SHORT__ = ['Jan','Feb','Mar','Apr','May','Jun','Jul','Aug','Sep','Oct','Nov','Dec'];
var __MONTHS_LONG__ = ['January','February','March','April','May','June','July','August','September','October','November','December'];
var __DAYS_SHORT__ = ['Sun','Mon','Tue','Wed','Thu','Fri','Sat'];
var __DAYS_LONG__ = ['Sunday','Monday','Tuesday','Wednesday','Thursday','Friday','Saturday'];

function __pad2__(n) { return n < 10 ? '0' + n : String(n); }

function __format_number__(n, minFrac, maxFrac, grouping) {
    if (typeof n !== 'number') n = Number(n);
    if (isNaN(n)) return 'NaN';
    var negative = n < 0;
    n = Math.abs(n);
    if (!isFinite(n)) return (negative ? '-' : '') + 'âˆž';
    maxFrac = Math.max(0, Math.min(20, maxFrac));
    minFrac = Math.max(0, Math.min(maxFrac, minFrac));
    var fixed = n.toFixed(maxFrac);
    var dot = fixed.indexOf('.');
    var intPart = dot < 0 ? fixed : fixed.slice(0, dot);
    var fracPart = dot < 0 ? '' : fixed.slice(dot + 1);
    while (fracPart.length > minFrac && fracPart.charAt(fracPart.length - 1) === '0') {
        fracPart = fracPart.slice(0, -1);
    }
    if (grouping !== false) {
        var grouped = '';
        for (var i = 0; i < intPart.length; i++) {
            if (i > 0 && (intPart.length - i) % 3 === 0) grouped += ',';
            grouped += intPart.charAt(i);
        }
        intPart = grouped;
    }
    return (negative ? '-' : '') + intPart + (fracPart ? '.' + fracPart : '');
}

var Intl = {
    Collator: function (locales, options) {
        if (!(this instanceof Intl.Collator)) return new Intl.Collator(locales, options);
        options = options || {};
        this.sensitivity = options.sensitivity || 'variant';
        this.usage = options.usage || 'sort';
        this.numeric = !!options.numeric;
        this._locale = locales === undefined ? 'en-US' : String(locales);
    },
    NumberFormat: function (locales, options) {
        if (!(this instanceof Intl.NumberFormat)) return new Intl.NumberFormat(locales, options);
        options = options || {};
        this.style = options.style || 'decimal';
        this.currency = options.currency ? String(options.currency) : undefined;
        this.useGrouping = options.useGrouping !== false;
        var defaultMin = this.style === 'currency' ? 2 : 0;
        this.minimumFractionDigits = options.minimumFractionDigits === undefined ? defaultMin : Number(options.minimumFractionDigits);
        var defaultMax = this.style === 'currency' ? 2 : (this.style === 'percent' ? 0 : 3);
        this.maximumFractionDigits = options.maximumFractionDigits === undefined ? defaultMax : Number(options.maximumFractionDigits);
        this.minimumIntegerDigits = options.minimumIntegerDigits === undefined ? 1 : Number(options.minimumIntegerDigits);
        this._locale = locales === undefined ? 'en-US' : String(locales);
    },
    DateTimeFormat: function (locales, options) {
        if (!(this instanceof Intl.DateTimeFormat)) return new Intl.DateTimeFormat(locales, options);
        this._locale = locales === undefined ? 'en-US' : String(locales);
        this.options = options || {};
    },
    PluralRules: function (locales, options) {
        if (!(this instanceof Intl.PluralRules)) return new Intl.PluralRules(locales, options);
        options = options || {};
        this.type = options.type || 'cardinal';
        this._locale = locales === undefined ? 'en-US' : String(locales);
    },
    getCanonicalLocales: function (locales) {
        __intl_canonical_depth__++;
        try {
            if (__intl_canonical_depth__ > 8) {
                throw new Error('Intl.getCanonicalLocales recursion depth exceeded');
            }
            if (locales === undefined) return [];
            if (typeof locales === 'string') return [locales];
            var out = [];
            for (var i = 0; i < locales.length; i++) out.push(String(locales[i]));
            return out;
        } finally {
            __intl_canonical_depth__--;
        }
    }
};
var __intl_canonical_depth__ = 0;
var __supported_locales_of_depth__ = 0;
function __supported_locales_of__(locales) {
    __supported_locales_of_depth__++;
    try {
        if (__supported_locales_of_depth__ > 8) {
            throw new Error('Intl.*.supportedLocalesOf recursion depth exceeded');
        }
        return Intl.getCanonicalLocales(locales);
    } finally {
        __supported_locales_of_depth__--;
    }
}
// The guarded static hooks are installed globally for the real probe. The
// depth guard turns self-referential `supportedLocalesOf` input (whose
// `toString` re-enters `supportedLocalesOf`) into a catchable JS Error instead
// of a native stack overflow. Depth 8 leaves room for legitimate nested calls
// while stopping the cycle immediately.
Intl.Collator.supportedLocalesOf = __supported_locales_of__;
Intl.NumberFormat.supportedLocalesOf = __supported_locales_of__;
Intl.DateTimeFormat.supportedLocalesOf = __supported_locales_of__;
Intl.PluralRules.supportedLocalesOf = __supported_locales_of__;

Intl.Locale = function (locale, options) {
    if (!(this instanceof Intl.Locale)) return new Intl.Locale(locale, options);
    options = options || {};
    var tag = String(locale === undefined ? 'en' : locale).replace(/_/g, '-');
    var parts = tag.split('-');
    this.language = parts[0] || 'en';
    var index = 1;
    if (parts[index] && parts[index].length === 4) {
        this.script = parts[index];
        index++;
    } else {
        this.script = undefined;
    }
    if (parts[index] && /^([A-Za-z]{2}|\d{3})$/.test(parts[index])) {
        this.region = parts[index].toUpperCase();
    } else {
        this.region = undefined;
    }
    this.baseName = this.language
        + (this.script ? '-' + this.script : '')
        + (this.region ? '-' + this.region : '');
    this.calendar = options.calendar;
    this.caseFirst = options.caseFirst;
    this.collation = options.collation;
    this.hourCycle = options.hourCycle;
    this.numeric = options.numeric;
    this.numberingSystem = options.numberingSystem;
    this.timeZone = options.timeZone;
    this.textInfo = {
        direction: ['ar', 'he', 'fa', 'ur'].indexOf(this.language) === -1 ? 'ltr' : 'rtl'
    };
};
Intl.Locale.prototype.toString = function () { return this.baseName; };
Intl.Locale.prototype.maximize = function () { return this; };
Intl.Locale.prototype.minimize = function () { return this; };
Intl.Locale.prototype.getTextInfo = function () { return this.textInfo; };
Intl.Locale.prototype.getCalendars = function () { return [this.calendar || 'gregory']; };
Intl.Locale.prototype.getCollations = function () { return [this.collation || 'default']; };
Intl.Locale.prototype.getHourCycles = function () { return [this.hourCycle || 'h12']; };
Intl.Locale.prototype.getNumberingSystems = function () { return [this.numberingSystem || 'latn']; };
Intl.Locale.prototype.getTimeZones = function () { return [this.timeZone || 'UTC']; };
Intl.Locale.prototype.getWeekInfo = function () {
    return { firstDay: 7, weekend: [6, 7], minimalDays: 1 };
};

Intl.Collator.prototype._key = function (value) {
    var s = String(value);
    if (this.sensitivity === 'base' || this.sensitivity === 'accent') s = s.toLowerCase();
    if (this.sensitivity === 'base' || this.sensitivity === 'case') {
        if (typeof s.normalize === 'function') {
            try { s = s.normalize('NFD').replace(/[\u0300-\u036f]/g, ''); } catch (e) {}
        }
    }
    return s;
};
Intl.Collator.prototype.compare = function (a, b) {
    var ka = this._key(a), kb = this._key(b);
    if (this.numeric) {
        var ra = ka.match(/(\d+|\D+)/g) || [], rb = kb.match(/(\d+|\D+)/g) || [];
        for (var i = 0; i < Math.min(ra.length, rb.length); i++) {
            var na = /^\d+$/.test(ra[i]), nb = /^\d+$/.test(rb[i]);
            if (na && nb) {
                var da = Number(ra[i]), db = Number(rb[i]);
                if (da !== db) return da < db ? -1 : 1;
            } else if (ra[i] !== rb[i]) {
                return ra[i] < rb[i] ? -1 : 1;
            }
        }
        if (ra.length !== rb.length) return ra.length < rb.length ? -1 : 1;
        return 0;
    }
    if (ka === kb) return 0;
    return ka < kb ? -1 : 1;
};
Intl.Collator.prototype.resolvedOptions = function () {
    return { locale: this._locale, usage: this.usage, sensitivity: this.sensitivity, numeric: this.numeric };
};

Intl.NumberFormat.prototype.format = function (value) {
    var n = Number(value);
    var prefix = '', suffix = '', minFrac = this.minimumFractionDigits, maxFrac = this.maximumFractionDigits;
    if (this.style === 'percent') {
        n = n * 100;
        suffix = '%';
    } else if (this.style === 'currency') {
        var symbols = { USD: '$', EUR: 'â‚¬', GBP: 'Â£', JPY: 'Â¥', CNY: 'Â¥', INR: 'â‚¹', KRW: 'â‚©', RUB: 'â‚½' };
        var sym = symbols[this.currency];
        prefix = sym ? sym : (this.currency ? this.currency + ' ' : '');
    }
    var text = __format_number__(n, minFrac, maxFrac, this.useGrouping);
    if (this.minimumIntegerDigits > 1) {
        var neg = text.charAt(0) === '-';
        var body = neg ? text.slice(1) : text;
        var dot = body.indexOf('.');
        var ip = dot < 0 ? body : body.slice(0, dot);
        var rest = dot < 0 ? '' : body.slice(dot);
        while (ip.length < this.minimumIntegerDigits) ip = '0' + ip;
        text = (neg ? '-' : '') + ip + rest;
    }
    return prefix + text + suffix;
};
Intl.NumberFormat.prototype.resolvedOptions = function () {
    return {
        locale: this._locale,
        style: this.style,
        currency: this.currency,
        minimumIntegerDigits: this.minimumIntegerDigits,
        minimumFractionDigits: this.minimumFractionDigits,
        maximumFractionDigits: this.maximumFractionDigits,
        useGrouping: this.useGrouping
    };
};

Intl.DateTimeFormat.prototype.format = function (date) {
    var d;
    if (date === undefined) d = new Date();
    else if (date instanceof Date) d = date;
    else d = new Date(date);
    if (isNaN(d.getTime())) return 'Invalid Date';
    var o = this.options || {};
    var hasDate = !!(o.year || o.month || o.day || o.weekday);
    var hasTime = !!(o.hour || o.minute || o.second || o.timeStyle);
    var out = [];
    if (o.weekday) {
        var wd = o.weekday === 'long' ? __DAYS_LONG__ : __DAYS_SHORT__;
        out.push(wd[d.getDay()]);
    }
    if (o.month) {
        var m = d.getMonth();
        if (o.month === 'long') out.push(__MONTHS_LONG__[m]);
        else if (o.month === 'short') out.push(__MONTHS_SHORT__[m]);
        else if (o.month === 'narrow') out.push(__MONTHS_LONG__[m].charAt(0));
        else if (o.month === '2-digit') out.push(__pad2__(m + 1));
        else out.push(String(m + 1));
    }
    if (o.day) out.push(o.day === '2-digit' ? __pad2__(d.getDate()) : String(d.getDate()));
    if (o.year) out.push(o.year === '2-digit' ? __pad2__(d.getFullYear() % 100) : String(d.getFullYear()));
    if (!hasDate && !hasTime) {
        out.push(String(d.getMonth() + 1) + '/' + String(d.getDate()) + '/' + String(d.getFullYear()));
    }
    if (hasTime) {
        var h = d.getHours(), min = d.getMinutes(), sec = d.getSeconds();
        var ampm = '';
        if (o.hour12) {
            ampm = h >= 12 ? ' PM' : ' AM';
            h = h % 12 || 12;
        }
        var hh = (o.hour === '2-digit' || o.hour12) ? __pad2__(h) : String(h);
        var time = hh + ':' + __pad2__(min);
        if (o.second) time += ':' + __pad2__(sec);
        if (o.hour12) time += ampm;
        out.push(time);
    }
    return out.join(' ');
};
Intl.DateTimeFormat.prototype.resolvedOptions = function () {
    return { locale: this._locale, timeZone: 'UTC' };
};

Intl.PluralRules.prototype.select = function (value) {
    var n = Number(value);
    if (this.type === 'ordinal') {
        var mod10 = n % 10, mod100 = n % 100;
        if (mod10 === 1 && mod100 !== 11) return 'one';
        if (mod10 === 2 && mod100 !== 12) return 'two';
        if (mod10 === 3 && mod100 !== 13) return 'few';
        return 'other';
    }
    return n === 1 ? 'one' : 'other';
};
Intl.PluralRules.prototype.resolvedOptions = function () {
    return { locale: this._locale, type: this.type, minimumIntegerDigits: 1, minimumFractionDigits: 0, maximumFractionDigits: 3 };
};

// â”€â”€ ReadableStream + reader â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€
// One stream class and one reader for both JS-created streams and fetch
// response bodies. Fetch bodies attach a native Rust stream id; constructed
// streams use a JS queue driven by the underlying source's start/pull.
function __stream_state__() {
    return {
        queue: [],
        pending: [],
        closed: false,
        errored: null,
        pulling: false,
        source: null,
        controller: null,
        nativeId: null
    };
}

function ReadableStream(underlyingSource, _strategy) {
    if (!(this instanceof ReadableStream)) return new ReadableStream(underlyingSource, _strategy);
    underlyingSource = underlyingSource || {};
    this._state = __stream_state__();
    this._state.source = underlyingSource;
    var self = this;
    var controller = {
        get desiredSize() {
            return self._state.pending.length ? 0 : (self._state.closed ? 0 : 1);
        },
        enqueue: function (chunk) {
            var st = self._state;
            if (st.closed) throw new TypeError('ReadableStream is closed');
            if (st.errored) throw st.errored;
            if (st.pending.length) {
                st.pending.shift().resolve({ done: false, value: chunk });
            } else {
                st.queue.push(chunk);
            }
        },
        close: function () {
            var st = self._state;
            if (st.closed || st.errored) return;
            st.closed = true;
            while (st.pending.length) {
                st.pending.shift().resolve({ done: true, value: undefined });
            }
        },
        error: function (e) {
            var st = self._state;
            if (st.closed || st.errored) return;
            st.errored = e instanceof Error ? e : new Error(String(e));
            while (st.pending.length) {
                st.pending.shift().reject(st.errored);
            }
        }
    };
    this._state.controller = controller;
    if (typeof underlyingSource.start === 'function') {
        try {
            var started = underlyingSource.start(controller);
            if (started && typeof started.then === 'function') {
                started.then(undefined, function (e) { controller.error(e); });
            }
        } catch (e) {
            controller.error(e);
        }
    }
}

ReadableStream.prototype.getReader = function () { return __make_reader__(this); };
ReadableStream.prototype.pipeTo = function (dest, _options) {
    var reader = this.getReader();
    var writer = dest && typeof dest.getWriter === 'function' ? dest.getWriter() : dest;
    function pump() {
        return reader.read().then(function (res) {
            if (res.done) {
                return writer && typeof writer.close === 'function' ? writer.close() : undefined;
            }
            return Promise.resolve(writer.write(res.value)).then(pump);
        });
    }
    return pump();
};
ReadableStream.prototype.pipeThrough = function (transform, options) {
    this.pipeTo(transform.writable, options).catch(function () {});
    return transform.readable;
};
ReadableStream.prototype.cancel = function (reason) {
    var st = this._state;
    st.closed = true;
    if (st.source && typeof st.source.cancel === 'function') {
        try { st.source.cancel(reason); } catch (e) {}
    }
    return Promise.resolve();
};

function __readable_stream_from_native__(nativeId) {
    var stream = new ReadableStream({});
    stream._state.nativeId = nativeId;
    return stream;
}

function __maybe_pull__(stream) {
    var st = stream._state;
    if (st.nativeId !== null || st.closed || st.errored || st.pulling) return;
    if (!st.source || typeof st.source.pull !== 'function') return;
    st.pulling = true;
    try {
        var result = st.source.pull(st.controller);
        if (result && typeof result.then === 'function') {
            result.then(
                function () { st.pulling = false; __maybe_pull__(stream); },
                function (e) { st.pulling = false; st.controller.error(e); }
            );
        } else {
            st.pulling = false;
        }
    } catch (e) {
        st.pulling = false;
        st.controller.error(e);
    }
}

function __make_reader__(stream) {
    var st = stream._state;
    return {
        read: function () {
            return new Promise(function (resolve, reject) {
                if (st.nativeId !== null) {
                    if (typeof __native_stream_read__ !== 'function') {
                        reject(new Error('no native stream source available'));
                        return;
                    }
                    __native_stream_read__(
                        st.nativeId,
                        function (done, value) { resolve({ done: done, value: value }); },
                        function (errMsg) { reject(new Error(errMsg)); }
                    );
                    return;
                }
                if (st.errored) { reject(st.errored); return; }
                if (st.queue.length) {
                    resolve({ done: false, value: st.queue.shift() });
                    return;
                }
                if (st.closed) {
                    resolve({ done: true, value: undefined });
                    return;
                }
                st.pending.push({ resolve: resolve, reject: reject });
                __maybe_pull__(stream);
            });
        },
        cancel: function (reason) { return stream.cancel(reason); },
        releaseLock: function () {},
        get closed() { return Promise.resolve(); }
    };
}

function WritableStream(underlyingSink, _strategy) {
    if (!(this instanceof WritableStream)) return new WritableStream(underlyingSink, _strategy);
    this._sink = underlyingSink || {};
    this._writer = null;
    this._closed = false;
    this._errored = null;
    var self = this;
    this._ready = Promise.resolve();
    if (typeof this._sink.start === 'function') {
        try {
            this._ready = Promise.resolve(this._sink.start({
                error: function (e) { self._errored = e; }
            }));
        } catch (e) {
            this._errored = e;
            this._ready = Promise.reject(e);
        }
        this._ready.catch(function () {});
    }
}
WritableStream.prototype.getWriter = function () {
    if (!this._writer) this._writer = __make_writer__(this);
    return this._writer;
};
WritableStream.prototype.abort = function (reason) {
    this._closed = true;
    if (typeof this._sink.abort === 'function') {
        try { return Promise.resolve(this._sink.abort(reason)); } catch (e) { return Promise.reject(e); }
    }
    return Promise.resolve();
};

function __make_writer__(stream) {
    var chain = stream._ready;
    function enqueue(fn) {
        var result = chain.then(fn);
        chain = result.catch(function () {});
        return result;
    }
    return {
        write: function (chunk) {
            return enqueue(function () {
                if (stream._errored) throw stream._errored;
                if (stream._closed) throw new TypeError('WritableStream is closed');
                if (typeof stream._sink.write === 'function') return stream._sink.write(chunk);
                return undefined;
            });
        },
        close: function () {
            return enqueue(function () {
                if (stream._closed) return;
                stream._closed = true;
                if (typeof stream._sink.close === 'function') return stream._sink.close();
                return undefined;
            });
        },
        abort: function (reason) {
            return enqueue(function () { return stream.abort(reason); });
        },
        releaseLock: function () {},
        get closed() { return Promise.resolve(); },
        get ready() { return chain; },
        get desiredSize() { return 1; }
    };
}

function TransformStream(transformer, writableStrategy, readableStrategy) {
    if (!(this instanceof TransformStream)) {
        return new TransformStream(transformer, writableStrategy, readableStrategy);
    }
    transformer = transformer || {};
    var readableController = null;
    var readable = new ReadableStream({
        start: function (controller) {
            readableController = controller;
            if (typeof transformer.start === 'function') {
                try { return transformer.start(controller); }
                catch (e) { controller.error(e); }
            }
        }
    }, readableStrategy);
    this.readable = readable;
    this.writable = new WritableStream({
        write: function (chunk) {
            return new Promise(function (resolve, reject) {
                try {
                    if (!readableController) {
                        reject(new Error('TransformStream is not started'));
                        return;
                    }
                    if (typeof transformer.transform === 'function') {
                        var result = transformer.transform(chunk, readableController);
                        if (result && typeof result.then === 'function') result.then(resolve, reject);
                        else resolve();
                    } else {
                        readableController.enqueue(chunk);
                        resolve();
                    }
                } catch (e) {
                    reject(e);
                }
            });
        },
        close: function () {
            return new Promise(function (resolve, reject) {
                try {
                    if (typeof transformer.flush === 'function') {
                        var result = transformer.flush(readableController);
                        if (result && typeof result.then === 'function') {
                            result.then(function () { readableController.close(); resolve(); }, reject);
                        } else {
                            readableController.close();
                            resolve();
                        }
                    } else {
                        readableController.close();
                        resolve();
                    }
                } catch (e) {
                    reject(e);
                }
            });
        },
        abort: function (reason) {
            if (readableController) readableController.error(reason);
        }
    }, writableStrategy);
}

function __encode_utf8__(input) {
    var s = String(input);
    var bytes = [];
    for (var i = 0; i < s.length; i++) {
        var code = s.charCodeAt(i);
        if (code < 0x80) {
            bytes.push(code);
        } else if (code < 0x800) {
            bytes.push(0xC0 | (code >> 6), 0x80 | (code & 0x3F));
        } else if (code >= 0xD800 && code <= 0xDBFF && i + 1 < s.length) {
            var next = s.charCodeAt(i + 1);
            if (next >= 0xDC00 && next <= 0xDFFF) {
                var cp = 0x10000 + ((code - 0xD800) << 10) + (next - 0xDC00);
                bytes.push(
                    0xF0 | (cp >> 18),
                    0x80 | ((cp >> 12) & 0x3F),
                    0x80 | ((cp >> 6) & 0x3F),
                    0x80 | (cp & 0x3F)
                );
                i++;
            } else {
                bytes.push(0xEF, 0xBF, 0xBD);
            }
        } else {
            bytes.push(0xE0 | (code >> 12), 0x80 | ((code >> 6) & 0x3F), 0x80 | (code & 0x3F));
        }
    }
    return new Uint8Array(bytes);
}

function __to_byte_view__(input) {
    if (input === undefined || input === null) return new Uint8Array(0);
    if (typeof input === 'string') return null;
    if (typeof ArrayBuffer !== 'undefined') {
        if (input instanceof ArrayBuffer) return new Uint8Array(input);
        if (typeof ArrayBuffer.isView === 'function' && ArrayBuffer.isView(input)) {
            return new Uint8Array(input.buffer, input.byteOffset, input.byteLength);
        }
    }
    if (typeof input.length === 'number') return input;
    return new Uint8Array(0);
}

function __decode_utf8__(bytes, ignoreBOM) {
    var n = bytes.length;
    var i = 0;
    var out = '';
    if (!ignoreBOM && n >= 3 &&
        (bytes[0] & 0xFF) === 0xEF && (bytes[1] & 0xFF) === 0xBB && (bytes[2] & 0xFF) === 0xBF) {
        i = 3;
    }
    while (i < n) {
        var b0 = bytes[i] & 0xFF;
        if (b0 < 0x80) {
            out += String.fromCharCode(b0);
            i += 1;
            continue;
        }
        var needed = 0;
        var cp = 0;
        var min = 0;
        if (b0 >= 0xC2 && b0 <= 0xDF) {
            needed = 1; cp = b0 & 0x1F; min = 0x80;
        } else if (b0 >= 0xE0 && b0 <= 0xEF) {
            needed = 2; cp = b0 & 0x0F; min = 0x800;
        } else if (b0 >= 0xF0 && b0 <= 0xF4) {
            needed = 3; cp = b0 & 0x07; min = 0x10000;
        } else {
            out += '\uFFFD';
            i += 1;
            continue;
        }
        if (i + needed >= n) {
            out += '\uFFFD';
            i += 1;
            continue;
        }
        var ok = true;
        for (var k = 1; k <= needed; k++) {
            var b = bytes[i + k] & 0xFF;
            if ((b & 0xC0) !== 0x80) { ok = false; break; }
            cp = (cp << 6) | (b & 0x3F);
        }
        if (!ok || cp < min || cp > 0x10FFFF || (cp >= 0xD800 && cp <= 0xDFFF)) {
            out += '\uFFFD';
            i += 1;
            continue;
        }
        i += needed + 1;
        if (cp >= 0x10000) {
            cp -= 0x10000;
            out += String.fromCharCode(0xD800 + (cp >> 10), 0xDC00 + (cp & 0x3FF));
        } else {
            out += String.fromCharCode(cp);
        }
    }
    return out;
}

// Minimal TextDecoder: UTF-8 only. Accepts ArrayBuffer, typed arrays, DataView,
// array-like byte buffers, and plain strings (fetch streams currently yield
// strings). Other encoding labels throw rather than mis-decoding.
function TextDecoder(encoding, options) {
    if (!(this instanceof TextDecoder)) return new TextDecoder(encoding, options);
    var label = (encoding === undefined || encoding === null) ? 'utf-8' : String(encoding).toLowerCase();
    if (label === 'utf-8' || label === 'utf8' || label === 'unicode-1-1-utf-8') {
        this.encoding = 'utf-8';
    } else {
        throw new RangeError('unsupported encoding: ' + label);
    }
    options = options || {};
    this.fatal = !!options.fatal;
    this.ignoreBOM = !!options.ignoreBOM;
}
TextDecoder.prototype.decode = function (input, _options) {
    var bytes = __to_byte_view__(input);
    if (bytes === null) return String(input);
    return __decode_utf8__(bytes, this.ignoreBOM);
};

// Minimal TextEncoder: UTF-8 bytes as a Uint8Array.
function TextEncoder() {
    if (!(this instanceof TextEncoder)) return new TextEncoder();
    this.encoding = 'utf-8';
}
TextEncoder.prototype.encode = function (input) {
    return __encode_utf8__(input === undefined || input === null ? '' : input);
};
TextEncoder.prototype.encodeInto = function (input, dest) {
    var bytes = __encode_utf8__(input === undefined || input === null ? '' : input);
    var n = Math.min(bytes.length, dest.length);
    for (var i = 0; i < n; i++) dest[i] = bytes[i];
    return { read: n, written: n };
};

// Minimal Blob: byte storage + type, .size, .text(), .arrayBuffer().
function Blob(parts, options) {
    if (!(this instanceof Blob)) return new Blob(parts, options);
    var chunks = [];
    var total = 0;
    parts = parts === undefined || parts === null ? [] : parts;
    for (var i = 0; i < parts.length; i++) {
        var p = parts[i];
        var chunk;
        if (p instanceof Blob) {
            chunk = p._bytes;
        } else if (typeof p === 'string') {
            chunk = __encode_utf8__(p);
        } else if (p instanceof ArrayBuffer) {
            chunk = new Uint8Array(p);
        } else if (p && p.buffer instanceof ArrayBuffer) {
            chunk = new Uint8Array(p.buffer, p.byteOffset || 0, p.byteLength === undefined ? p.length : p.byteLength);
        } else {
            chunk = __encode_utf8__(String(p));
        }
        chunks.push(chunk);
        total += chunk.length;
    }
    var bytes = new Uint8Array(total);
    var offset = 0;
    for (var j = 0; j < chunks.length; j++) {
        bytes.set(chunks[j], offset);
        offset += chunks[j].length;
    }
    this._bytes = bytes;
    this._type = options && options.type ? String(options.type).toLowerCase() : '';
}
Object.defineProperties(Blob.prototype, {
    size: { get: function () { return this._bytes.length; } },
    type: { get: function () { return this._type; } }
});
Blob.prototype.text = function () {
    var bytes = this._bytes;
    return Promise.resolve(new TextDecoder('utf-8').decode(bytes));
};
Blob.prototype.arrayBuffer = function () {
    var copy = new Uint8Array(this._bytes.length);
    copy.set(this._bytes);
    return Promise.resolve(copy.buffer);
};
Blob.prototype.slice = function (start, end, contentType) {
    var bytes = this._bytes.slice(start === undefined ? 0 : Number(start) | 0, end === undefined ? this._bytes.length : Number(end) | 0);
    var blob = new Blob([]);
    blob._bytes = bytes;
    blob._type = contentType === undefined || contentType === null ? this._type : String(contentType).toLowerCase();
    return blob;
};
Blob.prototype.stream = function () {
    var bytes = this._bytes;
    var sent = false;
    return new ReadableStream({
        pull: function (controller) {
            if (sent) { controller.close(); return; }
            sent = true;
            if (bytes.length) controller.enqueue(new Uint8Array(bytes));
            controller.close();
        }
    });
};

var __BASE64_ALPHABET__ = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/';
function btoa(binary) {
    var text = String(binary);
    var out = '';
    var i = 0;
    while (i < text.length) {
        var a = text.charCodeAt(i++) & 0xFF;
        var b = i < text.length ? text.charCodeAt(i++) & 0xFF : -1;
        var c = i < text.length ? text.charCodeAt(i++) & 0xFF : -1;
        out += __BASE64_ALPHABET__.charAt(a >> 2);
        out += __BASE64_ALPHABET__.charAt(((a & 3) << 4) | (b < 0 ? 0 : b >> 4));
        out += b < 0 ? '=' : __BASE64_ALPHABET__.charAt(((b & 15) << 2) | (c < 0 ? 0 : c >> 6));
        out += c < 0 ? '=' : __BASE64_ALPHABET__.charAt(c & 63);
    }
    return out;
}
function atob(encoded) {
    var text = String(encoded).replace(/[\s=]+/g, '');
    var out = '';
    var i = 0;
    while (i < text.length) {
        var a = __BASE64_ALPHABET__.indexOf(text.charAt(i++));
        var b = i < text.length ? __BASE64_ALPHABET__.indexOf(text.charAt(i++)) : -1;
        var c = i < text.length ? __BASE64_ALPHABET__.indexOf(text.charAt(i++)) : -1;
        var d = i < text.length ? __BASE64_ALPHABET__.indexOf(text.charAt(i++)) : -1;
        if (a < 0) throw new Error('atob: invalid base64');
        out += String.fromCharCode((a << 2) | (b < 0 ? 0 : b >> 4));
        if (b >= 0 && c >= 0) out += String.fromCharCode(((b & 15) << 4) | (c >> 2));
        if (c >= 0 && d >= 0) out += String.fromCharCode(((c & 3) << 6) | d);
    }
    return out;
}

function FileReader() {
    if (!(this instanceof FileReader)) return new FileReader();
    this.readyState = 0;
    this.result = null;
    this.error = null;
    this._listeners = {};
}
FileReader.EMPTY = 0;
FileReader.LOADING = 1;
FileReader.DONE = 2;
FileReader.prototype.addEventListener = function (type, fn) {
    type = String(type);
    if (!this._listeners[type]) this._listeners[type] = [];
    if (this._listeners[type].indexOf(fn) === -1) this._listeners[type].push(fn);
};
FileReader.prototype.removeEventListener = function (type, fn) {
    var list = this._listeners[String(type)] || [];
    var idx = list.indexOf(fn);
    if (idx >= 0) list.splice(idx, 1);
};
FileReader.prototype.dispatchEvent = function (event) {
    if (!event || !event.type) return true;
    event.target = this;
    event.currentTarget = this;
    var inline = this['on' + event.type];
    if (typeof inline === 'function') {
        try { inline.call(this, event); } catch (e) {}
    }
    var list = (this._listeners[event.type] || []).slice();
    for (var i = 0; i < list.length; i++) {
        try { list[i].call(this, event); } catch (e) {}
    }
    return !event.defaultPrevented;
};
function __file_reader_fire__(reader, type) {
    var event = new Event(type);
    event.result = reader.result;
    event.error = reader.error;
    reader.dispatchEvent(event);
}
FileReader.prototype.abort = function () {
    if (this.readyState === FileReader.DONE) return;
    this.readyState = FileReader.DONE;
    this.error = new DOMException('The read was aborted.', 'AbortError');
    __file_reader_fire__(this, 'abort');
    __file_reader_fire__(this, 'loadend');
};
function __file_reader_start__(reader, blob, convert) {
    if (!blob || blob._bytes === undefined) {
        reader.readyState = FileReader.DONE;
        reader.error = new DOMException('FileReader: expected a Blob', 'TypeError');
        setTimeout(function () {
            __file_reader_fire__(reader, 'error');
            __file_reader_fire__(reader, 'loadend');
        }, 0);
        return;
    }
    reader.readyState = FileReader.LOADING;
    reader.result = null;
    reader.error = null;
    __file_reader_fire__(reader, 'loadstart');
    setTimeout(function () {
        try {
            reader.result = convert(blob);
            reader.readyState = FileReader.DONE;
            reader.error = null;
            __file_reader_fire__(reader, 'load');
        } catch (e) {
            reader.readyState = FileReader.DONE;
            reader.error = e;
            __file_reader_fire__(reader, 'error');
        }
        __file_reader_fire__(reader, 'loadend');
    }, 0);
}
FileReader.prototype.readAsArrayBuffer = function (blob) {
    __file_reader_start__(this, blob, function (b) {
        var copy = new Uint8Array(b._bytes.length);
        copy.set(b._bytes);
        return copy.buffer;
    });
};
FileReader.prototype.readAsText = function (blob, encoding) {
    __file_reader_start__(this, blob, function (b) {
        return new TextDecoder(encoding || 'utf-8').decode(b._bytes);
    });
};
FileReader.prototype.readAsDataURL = function (blob) {
    __file_reader_start__(this, blob, function (b) {
        var binary = '';
        for (var i = 0; i < b._bytes.length; i++) binary += String.fromCharCode(b._bytes[i]);
        return 'data:' + (b.type || 'application/octet-stream') + ';base64,' + btoa(binary);
    });
};
FileReader.prototype.readAsBinaryString = function (blob) {
    __file_reader_start__(this, blob, function (b) {
        var binary = '';
        for (var i = 0; i < b._bytes.length; i++) binary += String.fromCharCode(b._bytes[i]);
        return binary;
    });
};

// Minimal File: Blob plus name and lastModified.
function File(parts, name, options) {
    if (!(this instanceof File)) return new File(parts, name, options);
    Blob.call(this, parts, options);
    this._name = String(name);
    this._lastModified = options && options.lastModified !== undefined
        ? Number(options.lastModified)
        : Date.now();
}
File.prototype = Object.create(Blob.prototype);
File.prototype.constructor = File;
Object.defineProperties(File.prototype, {
    name: { get: function () { return this._name; } },
    lastModified: { get: function () { return this._lastModified; } }
});

// Minimal TextEncoderStream: one readable + one writable, UTF-8 encodes writes.
function TextEncoderStream() {
    if (!(this instanceof TextEncoderStream)) return new TextEncoderStream();
    var readable = new ReadableStream({});
    var controller = readable._state.controller;
    this.readable = readable;
    this.writable = {
        locked: false,
        getWriter: function () {
            return {
                write: function (chunk) {
                    controller.enqueue(__encode_utf8__(chunk));
                    return Promise.resolve();
                },
                close: function () { controller.close(); return Promise.resolve(); },
                abort: function (e) { controller.error(e); return Promise.resolve(); },
                releaseLock: function () {},
                get closed() { return Promise.resolve(); }
            };
        }
    };
}

// Minimal TextDecoderStream plus common ReadableStream helpers.
ReadableStream.prototype.tee = function () {
    var reader = this.getReader();
    var branch1 = new ReadableStream({});
    var branch2 = new ReadableStream({});
    var c1 = branch1._state.controller;
    var c2 = branch2._state.controller;
    (function pump() {
        reader.read().then(function (res) {
            if (res.done) { c1.close(); c2.close(); return; }
            c1.enqueue(res.value);
            c2.enqueue(res.value);
            pump();
        }, function (e) { c1.error(e); c2.error(e); });
    })();
    return [branch1, branch2];
};
if (typeof Symbol !== 'undefined' && Symbol.asyncIterator) {
    ReadableStream.prototype[Symbol.asyncIterator] = function () {
        var reader = this.getReader();
        return {
            next: function () { return reader.read(); },
            return: function () { if (reader.cancel) reader.cancel(); return Promise.resolve({ done: true, value: undefined }); }
        };
    };
}
function TextDecoderStream(encoding, options) {
    if (!(this instanceof TextDecoderStream)) return new TextDecoderStream(encoding, options);
    var decoder = new TextDecoder(encoding, options);
    var readable = new ReadableStream({});
    var controller = readable._state.controller;
    this.readable = readable;
    this.writable = {
        locked: false,
        getWriter: function () {
            return {
                write: function (chunk) {
                    try {
                        var bytes = chunk;
                        if (typeof chunk === 'string') {
                            var text = chunk;
                            if (text) controller.enqueue(text);
                            return Promise.resolve();
                        }
                        var out = decoder.decode(bytes, { stream: true });
                        if (out) controller.enqueue(out);
                        return Promise.resolve();
                    } catch (e) { return Promise.reject(e); }
                },
                close: function () {
                    try {
                        var tail = decoder.decode();
                        if (tail) controller.enqueue(tail);
                        controller.close();
                        return Promise.resolve();
                    } catch (e) { return Promise.reject(e); }
                },
                abort: function (e) { controller.error(e); return Promise.resolve(); },
                releaseLock: function () {},
                get closed() { return Promise.resolve(); }
            };
        }
    };
}
globalThis.TextDecoderStream = TextDecoderStream;
