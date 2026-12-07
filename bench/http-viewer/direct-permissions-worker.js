// direct-permissions.html's worker (task 6a3e0): what a dedicated worker reads from
// navigator.permissions and navigator.storage, on the route the page's runtime takes
(async function () {
  const out = {query: {}};
  for (const name of ["geolocation", "notifications", "persistent-storage", "camera"]) {
    out.query[name] = await navigator.permissions.query({name}).then(s => s.state, e => e.name);
  }
  out.persisted = await navigator.storage.persisted().then(v => v, e => e.name);
  out.estimate = await navigator.storage.estimate().then(e => [e.quota, typeof e.usage], e => e.name);
  postMessage(out);
})().catch(e => postMessage({error: String(e)}));
