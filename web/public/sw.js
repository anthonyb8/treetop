// Keeps nothing and answers no requests, so every page and file comes from
// the server and a phone can never be left running a copy the server has
// moved on from. Earlier workers kept the app in a cache, which taking over
// deletes; the registration stays.

self.addEventListener("install", () => {
  void self.skipWaiting();
});

self.addEventListener("activate", (event) => {
  event.waitUntil(
    caches
      .keys()
      .then((keys) => Promise.all(keys.map((key) => caches.delete(key))))
      .then(() => self.clients.claim()),
  );
});
