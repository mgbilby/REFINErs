// REFINErs wasm harness service worker — offline caching for the
// harness/demo page (the real app shell has its own sw.js in
// crates/refiners-app, built into dist/ by trunk).
//
// Strategy (same rules as the app's worker, distinct cache name so the
// two never share entries if both are served from one origin):
// - Navigations: network-first, cached shell as the offline fallback.
// - Same-origin GET static assets (harness.js, pkg/ wasm + JS glue,
//   duckdb-glue.js, vendor/): cache-first, populated at runtime.
// - Cross-origin and non-GET requests: network-only, never cached.
//
// Bump CACHE_VERSION when the strategy changes; activate deletes older
// `refiners-harness-shell-*` caches.

const CACHE_VERSION = 'v2';
const CACHE_PREFIX = 'refiners-harness-shell-';
const CACHE_NAME = `${CACHE_PREFIX}${CACHE_VERSION}`;
const SHELL_URLS = ['./', 'index.html', 'manifest.json', 'icon.svg', 'harness.js'];
const UNCACHEABLE_PREFIXES = ['/api', '/mcp', '/recon'];

function isUncacheablePath(url) {
  const path = url.pathname;
  return UNCACHEABLE_PREFIXES.some(
    (prefix) => path === prefix || path.startsWith(`${prefix}/`)
  );
}

function isCacheableResponse(response) {
  if (!response || !response.ok) {
    return false;
  }
  const cacheControl = (response.headers.get('cache-control') || '').toLowerCase();
  const directives = cacheControl.split(',').map((part) => part.trim().split('=')[0]);
  return !directives.includes('no-store') && !directives.includes('private');
}

self.addEventListener('install', (event) => {
  event.waitUntil(
    caches.open(CACHE_NAME).then((cache) =>
      Promise.all(
        SHELL_URLS.map((url) =>
          fetch(url)
            .then((response) => {
              if (isCacheableResponse(response)) {
                return cache.put(url, response);
              }
              return undefined;
            })
            .catch(() => undefined)
        )
      )
    )
  );
  self.skipWaiting();
});

self.addEventListener('activate', (event) => {
  event.waitUntil(
    caches
      .keys()
      .then((names) =>
        Promise.all(
          names
            .filter((name) => name.startsWith(CACHE_PREFIX) && name !== CACHE_NAME)
            .map((name) => caches.delete(name))
        )
      )
      .then(() => self.clients.claim())
  );
});

self.addEventListener('fetch', (event) => {
  const request = event.request;
  if (request.method !== 'GET') {
    return; // network-only: never intercept POSTs
  }
  const url = new URL(request.url);
  if (
    url.origin !== self.location.origin ||
    isUncacheablePath(url) ||
    request.headers.has('authorization')
  ) {
    return; // network-only: cross-origin, API/MCP/recon, and authorized requests bypass the cache
  }
  if (request.mode === 'navigate') {
    event.respondWith(
      fetch(request)
        .then((response) => {
          if (isCacheableResponse(response)) {
            const copy = response.clone();
            caches.open(CACHE_NAME).then((cache) => cache.put('index.html', copy));
          }
          return response;
        })
        .catch(() =>
          caches.open(CACHE_NAME).then((cache) =>
            cache.match('index.html').then((cached) => cached || cache.match('./'))
          )
        )
    );
    return;
  }
  event.respondWith(
    caches.match(request).then((cached) => {
      if (cached) {
        return cached;
      }
      return fetch(request).then((response) => {
        if (isCacheableResponse(response)) {
          const copy = response.clone();
          caches.open(CACHE_NAME).then((cache) => cache.put(request, copy));
        }
        return response;
      });
    })
  );
});
