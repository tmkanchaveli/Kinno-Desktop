(function(host, id, rawArgs, rawSettings, layout, limit) {
    "use strict";
    const root = globalThis;
    const parse = JSON.parse;
    const stringify = JSON.stringify;
    const args = parse(rawArgs);
    const noop = () => {};
    const call = (name, input) => {
        const value = host(name, input);
        if (typeof value !== "string") throw new Error("Operation unavailable");
        return value;
    };

    // This context receives no loaders, host handles or application keys.
    // Remove dynamic code constructors as well as the global bindings.
    for (const sample of [function(){}, async function(){}, function*(){}, async function*(){}]) {
        Object.defineProperty(Object.getPrototypeOf(sample), "constructor",
            { value: undefined, configurable: false, writable: false });
    }
    for (const key of ["eval", "Function", "SharedArrayBuffer", "Atomics", "WebAssembly"]) {
        Object.defineProperty(root, key, { value: undefined, configurable: false, writable: false });
    }
    Object.assign(root, {
        global: root, self: root, window: root, module: {exports:{}},
        console: Object.freeze({ log:noop, info:noop, warn:noop, error:noop, debug:noop, trace:noop }),
        SCRAPER_ID: id, SCRAPER_SETTINGS: parse(rawSettings), TMDB_API_KEY: "",
        __get_call_args: () => rawArgs,
        __get_scraper_id: () => id,
        __get_scraper_settings: () => rawSettings,
        __get_tmdb_api_key: () => "",
        atob: s => call("atob", String(s)),
        btoa: s => call("btoa", String(s))
    });
    root.exports = root.module.exports;

    const escapeQuery = v => encodeURIComponent(String(v))
        .replace(/%20/g, "+")
        .replace(/[!'()~]/g, c => "%" + c.charCodeAt(0).toString(16).toUpperCase());
    const unescapeQuery = v => decodeURIComponent(v.replace(/\+/g, " "));
    class Params {
        constructor(input="") {
            this.list = [];
            if (typeof input === "string") {
                for (const pair of input.replace(/^\?/, "").split("&")) {
                    if (!pair) continue;
                    const i = pair.indexOf("=");
                    this.append(unescapeQuery(i < 0 ? pair : pair.slice(0,i)),
                        unescapeQuery(i < 0 ? "" : pair.slice(i+1)));
                }
            } else {
                for (const [k,v] of input[Symbol.iterator] ? input : Object.entries(input)) this.append(k, v);
            }
        }
        append(k,v) { this.list.push([String(k),String(v)]); }
        delete(k) { this.list = this.list.filter(e => e[0] !== String(k)); }
        get(k) { return this.list.find(e => e[0] === String(k))?.[1] ?? null; }
        getAll(k) { return this.list.filter(e => e[0] === String(k)).map(e => e[1]); }
        has(k) { return this.get(k) !== null; }
        set(k,v) {
            const index = this.list.findIndex(e => e[0] === String(k));
            this.delete(k);
            if (index < 0) this.append(k,v);
            else this.list.splice(index,0,[String(k),String(v)]);
        }
        entries() { return this.list[Symbol.iterator](); }
        keys() { return this.list.map(e => e[0])[Symbol.iterator](); }
        values() { return this.list.map(e => e[1])[Symbol.iterator](); }
        [Symbol.iterator]() { return this.entries(); }
        forEach(fn) { for (const [k,v] of this.list) fn(v,k,this); }
        toString() { return this.list.map(([k,v]) => escapeQuery(k)+"="+escapeQuery(v)).join("&"); }
    }
    root.URLSearchParams = Params;
    root.URL = class URL {
        constructor(raw,base) {
            const data = parse(call("url", stringify([String(raw),base == null ? null : String(base)])));
            Object.assign(this, data);
            this.host = this.hostname + (this.port ? ":"+this.port : "");
            this.searchParams = new Params(this.query);
        }
        get search() { const q = this.searchParams.toString(); return q ? "?"+q : ""; }
        set search(v) { this.searchParams = new Params(String(v)); }
        get href() { return this.origin+this.pathname+this.search+this.hash; }
        toString() { return this.href; }
        toJSON() { return this.href; }
    };

    root.TextEncoder = class TextEncoder {
        encode(v="") {
            const raw = encodeURIComponent(String(v)).replace(/%([0-9A-F]{2})/g,
                (_,n) => String.fromCharCode(parseInt(n,16)));
            return Uint8Array.from(raw, c => c.charCodeAt(0));
        }
    };
    root.TextDecoder = class TextDecoder {
        constructor(encoding="utf-8") {
            if (!/^utf-?8$/i.test(encoding)) throw new Error("Unsupported encoding");
        }
        decode(input=new Uint8Array()) {
            const bytes = ArrayBuffer.isView(input)
                ? new Uint8Array(input.buffer,input.byteOffset,input.byteLength) : new Uint8Array(input);
            let text = "";
            for (const n of bytes) text += "%"+n.toString(16).padStart(2,"0");
            return decodeURIComponent(text);
        }
    };
    const pending = new Set();
    let timer = 0;
    root.setTimeout = (fn, delay=0, ...argv) => {
        if (typeof fn !== "function" || pending.size >= 32) throw new Error("Timer unavailable");
        const ms = Math.trunc(Number(delay));
        if (!(ms>=0 && ms<=1000)) throw new Error("Unsupported delay");
        const key = ++timer;
        pending.add(key);
        Promise.resolve().then(() => {
            if (pending.delete(key)) {
                call("sleep",String(ms));
                fn(...argv);
            }
        });
        return key;
    };
    root.clearTimeout = key => { pending.delete(key); };
    root.AbortController = class AbortController {
        constructor() { this.signal = {aborted:false}; }
        abort() { this.signal.aborted = true; }
    };
    root.fetch = async function(resource, options={}) {
        const method = String(options.method ?? "GET").toUpperCase();
        const url = String(resource);
        if (options.signal?.aborted || options.body != null ||
            (options.headers != null && Object.keys(options.headers).length) ||
            (options.credentials != null && options.credentials !== "omit") ||
            (options.redirect != null && options.redirect !== "error") ||
            !["GET","HEAD"].includes(method)) throw new Error("Request unavailable");
        const raw = call("fetch",method+"\n"+url);
        const status = Number(raw.slice(0,3));
        const text = raw.slice(4);
        return Object.freeze({url, status, ok:status>=200 && status<300,
            text:async () => text, json:async () => parse(text)});
    };

    return async function(body) {
        body();
        const key = layout ? "onSettings" : "getStreams";
        const fn = root.module?.exports?.[key] ?? root[key];
        if (typeof fn !== "function") throw new Error("Missing entry point");
        const rows = await (layout ? fn() : fn(args.tmdbId, args.mediaType,
            args.season ?? undefined, args.episode ?? undefined));
        if (!Array.isArray(rows) || rows.length > (layout ? 64 : 300))
            throw new Error("Invalid result");
        const result = stringify(rows);
        if (result.length > limit) throw new Error("Result too large");
        return result;
    };
})
