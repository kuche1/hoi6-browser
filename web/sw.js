// Offline play: keeps a copy of the game's files, so single player still
// loads when the server (or the proxy in front of it) is down.
//
// Every file is fetched from the network first, so updates come through
// at once; the copy is only used when the network fails or answers with
// an error (a proxy's 502 when the game server is down).
//
// Browsers only run service workers over HTTPS or on localhost /
// 127.0.0.1, not on plain http:// from any other address; there the game
// works as before, just not offline. localhost and 127.0.0.1 count as two
// sites, each with its own copy: test offline on the one you loaded while
// the server was up.

const CACHE = "salient";
const FILES = ["./", "index.html", "mq_js_bundle.js", "hoi6-browser.wasm"];

self.addEventListener("install", (event) => {
    event.waitUntil(caches.open(CACHE).then((cache) => cache.addAll(FILES)));
    self.skipWaiting();
});

self.addEventListener("activate", (event) => {
    event.waitUntil(self.clients.claim());
});

self.addEventListener("fetch", (event) => {
    const request = event.request;
    const url = new URL(request.url);
    // Only the game's own files; the server check (a HEAD request) and
    // the multiplayer WebSocket go straight to the network.
    if (request.method !== "GET" || url.origin !== location.origin || url.pathname.endsWith("/ws")) {
        return;
    }
    event.respondWith(networkFirst(request));
});

async function networkFirst(request) {
    const cache = await caches.open(CACHE);
    // The page itself is kept under one name, however it was asked for.
    const key = request.mode === "navigate" ? "./" : request;
    try {
        const response = await fetch(request);
        if (response.ok) {
            await cache.put(key, response.clone());
            return response;
        }
        return (await cache.match(key)) || response;
    } catch (error) {
        const copy = await cache.match(key);
        if (copy) {
            return copy;
        }
        throw error;
    }
}
