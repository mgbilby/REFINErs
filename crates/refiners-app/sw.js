// REFINErs service worker — offline app-shell caching.
//
// Caching strategy (mirrors the host-tested classification in
// refiners-app/src/state.rs — cache_policy_for / cache_name / CACHE_VERSION;
// the SW_JS include_str! host tests assert this file stays in sync):
//
// - Navigation requests (page loads): NETWORK-FIRST, falling back to the
//   cached shell when offline. Online users always get the newest
//   index.html; offline users get the last cached one.
// - Same-origin GET static assets (JS glue, wasm, css, icons, the
//   manifest): CACHE-FIRST, populated at runtime on first fetch. Trunk
//   content-hashes its output filenames, so a precache list cannot be
//   written at author time — runtime caching handles any hash.
// - Vendored DuckDB-WASM files (/duckdb-glue.js and /vendor/duckdb/*):
//   STALE-WHILE-REVALIDATE. These filenames are NOT content-hashed, so
//   plain cache-first would pin a re-pinned vendor bundle
//   (scripts/fetch_duckdb.sh) out of returning users' reach forever.
//   SWR serves the cached copy immediately and revalidates in the
//   background, so an updated bundle reaches users on the load after
//   the one that fetched it — with no per-session re-download of the
//   ~34MB wasm.
// - Everything else — cross-origin requests (reconciliation services
//   like wikidata.reconci.link) and non-GET requests — NETWORK-ONLY,
//   never cached: recon data must stay fresh and POST bodies must never
//   be replayed from a cache.
//
// Version discipline (manual — no build step injects a build id; the
// build.sh injection idea is deferred to the owner): bump CACHE_VERSION
// whenever the strategy or the shell changes AND whenever the vendored
// DuckDB bundle is re-pinned (scripts/fetch_duckdb.sh). The activate
// handler deletes older `refiners-shell-*` caches, which is what
// actually propagates a new vendor bundle to installed users.
//
// Deployment note (owner open decision): the glue and its vendored files
// must be served same-origin at the web root (/duckdb-glue.js and
// /vendor/duckdb/*). A trunk-built dist/ does NOT contain them — trunk
// copies only manifest.json, icon.svg and this worker — so serve dist/
// alongside crates/refiners-web/static (or copy the files in). Without
// them the app still works: DuckDB features self-gate as unavailable.
//
// First load offline: the install precache covers only the shell root
// documents; trunk's hashed JS/wasm are runtime-cached during the first
// ONLINE page load, and the vendor bundle only after the first DuckDB
// use. A browser that has never been online cannot load the app
// offline; after one online visit the shell works offline, and DuckDB
// works offline once it has been used online at least once.
//
// Registration lives in index.html. Service workers require a secure
// context (HTTPS or localhost) — devserver on 127.0.0.1 qualifies.

const CACHE_VERSION = 'v3';
const CACHE_NAME = `refiners-shell-${CACHE_VERSION}`;
// Vendored DuckDB-WASM files: fixed (unhashed) names, re-pinned by
// scripts/fetch_duckdb.sh — stale-while-revalidate, see the header.
// Mirrored by VENDOR_GLUE_PATH / VENDOR_PREFIX in state.rs.
const VENDOR_GLUE = '/duckdb-glue.js';
const VENDOR_PREFIX = '/vendor/duckdb/';
const SHELL_URLS = ['./', 'index.html', 'manifest.json', 'icon.svg'];
const UNCACHEABLE_PREFIXES = ['/api', '/mcp', '/recon'];

function isVendorUrl(url) {
  const path = url.pathname;
  if (path === VENDOR_GLUE || path.startsWith(VENDOR_PREFIX)) {
    return true;
  }
  const scopePath = new URL(self.registration.scope).pathname.replace(/\/$/, '');
  if (!scopePath) {
    return false;
  }
  return path === `${scopePath}${VENDOR_GLUE}` || path.startsWith(`${scopePath}${VENDOR_PREFIX}`);
}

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
  // Precache the shell root documents so the first offline load works.
  // Best-effort per URL: one missing file (partial deploy, subpath
  // quirk) must not fail the whole install, and responses marked
  // no-store/private or non-OK are never written to Cache Storage.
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
            .filter((name) => name.startsWith('refiners-shell-') && name !== CACHE_NAME)
            .map((name) => caches.delete(name))
        )
      )
      .then(() => self.clients.claim())
  );
});

self.addEventListener('fetch', (event) => {
  const request = event.request;

  // Network-only: non-GET requests (reconcile/extend POSTs) are never
  // intercepted or cached.
  if (request.method !== 'GET') {
    return;
  }

  const url = new URL(request.url);

  // Network-only: cross-origin requests (recon services, CDNs), API/MCP/recon
  // endpoints, and requests carrying Authorization headers bypass the cache.
  if (
    url.origin !== self.location.origin ||
    isUncacheablePath(url) ||
    request.headers.has('authorization')
  ) {
    return;
  }

  // Network-first for page loads, with the cached shell as the offline
  // fallback (scoped to this version's cache). Only successful, cacheable
  // responses replace the cached shell.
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

  // Stale-while-revalidate for the vendored DuckDB-WASM files: their
  // names are fixed (not content-hashed), so cache-first would pin a
  // re-pinned bundle out of reach. The network fetch starts immediately
  // and is kept alive with waitUntil so the revalidation completes even
  // when a cached copy answers right away; a cache miss awaits the same
  // fetch, so nothing is downloaded twice. A failed revalidation is
  // swallowed by waitUntil (the cached copy was already served); a
  // failed fetch on a cache miss rejects respondWith, which surfaces as
  // an ordinary network error.
  if (isVendorUrl(url)) {
    const network = fetch(request).then((response) => {
      if (isCacheableResponse(response)) {
        const copy = response.clone();
        caches.open(CACHE_NAME).then((cache) => cache.put(request, copy));
      }
      return response;
    });
    event.waitUntil(network.then(() => undefined, () => undefined));
    event.respondWith(
      caches
        .open(CACHE_NAME)
        .then((cache) => cache.match(request))
        .then((cached) => cached || network)
    );
    return;
  }

  // Cache-first for same-origin static assets, populated at runtime.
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
