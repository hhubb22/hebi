// Keep this adapter on the trusted reader origin, outside document frames.
export function openSidecars(name) {
  return new Promise((resolve, reject) => {
    const request = indexedDB.open(name, 1);
    request.onupgradeneeded = () => request.result.createObjectStore("journals");
    request.onerror = () => reject(request.error);
    request.onsuccess = () => {
      const db = request.result;
      db.onversionchange = () => db.close();
      resolve(db);
    };
  });
}

export function keyFor({ user_id, identity: { document_id, revision } }) {
  const type = Object.hasOwn(revision, "Stable") ? "Stable" : "Temporary";
  return [user_id, document_id, type, revision[type]];
}

// The journal transform must be synchronous. Awaiting a worker or network
// response inside onsuccess could let IndexedDB auto-commit between get/put.
export function transact(db, scope, authorize, apply) {
  return new Promise((resolve, reject) => {
    const key = keyFor(scope);
    const tx = db.transaction("journals", "readwrite", { durability: "strict" });
    const store = tx.objectStore("journals");
    let reply, failure;
    tx.onabort = () => reject(failure ?? tx.error ?? Error("sidecar aborted"));
    tx.oncomplete = () => {
      try {
        if (authorize("deliver") !== true) throw Error("sidecar access expired");
        resolve(reply);
      } catch (error) {
        reject(error);
      }
    };
    function checked(phase, action) {
      try {
        if (authorize(phase) !== true) throw Error("sidecar access expired");
        action();
      } catch (error) {
        failure = error;
        tx.abort();
      }
    }
    const get = store.get(key);
    get.onsuccess = () => checked("load", () => {
      const previous = get.result;
      if (previous !== undefined && (!(previous instanceof Uint8Array) || !previous.length)) {
        throw Error("invalid sidecar image");
      }
      const result = apply(previous);
      if (!Object.hasOwn(result, "reply")) throw Error("invalid synchronous result");
      reply = result.reply;
      if (result.image) {
        checked("stage", () => {
          store.put(result.image, key).onsuccess = () => checked("publish", () => tx.commit());
        });
      }
    });
  });
}

// ABI of examples/sidecar.rs. Only the test commands and small results are
// JSON; the durable image stays opaque, including all 64-bit coordinates.
export function applyProbe(api, command, previous = new Uint8Array()) {
  const request = new TextEncoder().encode(JSON.stringify(command));
  const size = request.length + previous.length;
  const ptr = api.hebi_buffer(size);
  if (!ptr) throw Error("sidecar request too large");
  const input = new Uint8Array(api.memory.buffer, ptr, size);
  input.set(request);
  input.set(previous, request.length);
  const length = api.hebi_apply(request.length);
  const output = api.hebi_buffer(length);
  if (!output || length < 4) throw Error("invalid sidecar response");
  const bytes = new Uint8Array(api.memory.buffer, output, length);
  const end = 4 + new DataView(bytes.buffer, output).getUint32(0, true);
  const reply = JSON.parse(new TextDecoder().decode(bytes.subarray(4, end)));
  const image = end < length ? bytes.slice(end) : undefined;
  return { reply, image };
}
