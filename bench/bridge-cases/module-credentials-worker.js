// module-credentials.html's classic worker: runs each script it is sent with importScripts. The scripts import() modules
// and post what came of it.
onmessage = event => {
  try { importScripts(event.data); } catch (e) { postMessage(`importScripts ${e.name}`); }
};
