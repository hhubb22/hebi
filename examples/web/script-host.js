// Test-only reader: no file, permission or resource API is exposed to the frames.
const views = new Map();
const traffic = new Map();
const blocked = [];
const fallback = document.querySelector("main");

function mount(name, origin, grant) {
  if (!grant) return;
  const frame = document.createElement("iframe");
  frame.name = name;
  frame.sandbox = "allow-scripts allow-same-origin";
  frame.src = `${origin}/${name}#${grant}`;
  views.set(name, { frame, origin, grant, ticks: 0 });
  fallback.hidden = true;
  document.body.append(frame);
}

function accepts(view, event) {
  return view.grant && event.source === view.frame.contentWindow &&
    event.origin === view.origin && typeof event.data === "string" &&
    event.data.length <= 64 && event.data === `tick:${view.grant}`;
}

addEventListener("message", event => {
  // Count raw heartbeats even after the bridge has stopped listening to a view.
  if (typeof event.data === "string" && event.data.startsWith("tick:")) {
    traffic.set(event.data, (traffic.get(event.data) ?? 0) + 1);
  }
  for (const view of views.values()) {
    if (!accepts(view, event)) continue;
    view.ticks++;
    view.last = event;
  }
});

addEventListener("securitypolicyviolation", event => {
  blocked.push([event.effectiveDirective, event.blockedURI]);
});

function dispose(grant) {
  for (const [name, view] of views) {
    if (view.grant !== grant) continue;
    view.grant = null;
    if (accepts(view, view.last)) throw Error("expired heartbeat accepted");
    views.delete(name);
    view.frame.remove();
  }
  fallback.hidden = views.size !== 0;
}
