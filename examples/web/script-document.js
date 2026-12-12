// Fixed local fixture. All observations are made inside the document itself.
const { reader, witness } = document.currentScript.dataset;

function separate(other) {
  try { void other.document; } catch (error) { return error.name === "SecurityError"; }
  return false;
}

function image(src) {
  return new Promise(resolve => {
    const img = new Image();
    img.onload = () => resolve(true);
    img.onerror = () => resolve(false);
    img.src = src;
  });
}

const report = { origin: self.origin, parentSeparate: separate(parent) };
if (location.pathname === "/box") {
  const canvas = document.createElement("canvas");
  canvas.width = 1024;
  canvas.height = 512;
  document.body.append(canvas);
  report.readerSeparate = separate(top);
  report.siblingSeparate = separate(top.frames[1]);
  report.noFrameElement = frameElement === null;
  report.overflow = canvas.offsetWidth > innerWidth && canvas.offsetHeight > innerHeight;
  parent.postMessage(report, location.origin);
} else {
  report.before = [localStorage.getItem("book"), sessionStorage.getItem("book")];
  if (location.pathname === "/first" || location.pathname === "/other") {
    localStorage.setItem("book", location.pathname);
    sessionStorage.setItem("book", location.pathname);
    // This request remains outstanding until the host disposes the document.
    addEventListener("load", () => setTimeout(() => image("/pending.svg"), 0));
  }
  if (location.pathname === "/first") {
    document.querySelector("article").textContent = "Chapter one";
    report.blocked = [];
    addEventListener("securitypolicyviolation", event => {
      report.blocked.push([event.effectiveDirective, event.blockedURI]);
    });
    Promise.all([
      image("/pixel.svg"), image(witness + "/element.svg"), image("/redirect.svg"),
      fetch(witness + "/api").then(() => true, () => false),
    ]).then(results => report.resources = results);
    document.querySelector("button").onclick = () => {
      const box = document.createElement("iframe");
      box.width = 180;
      box.height = 90;
      box.sandbox = "allow-scripts";
      box.src = "/box";
      addEventListener("message", event => {
        if (event.source !== box.contentWindow || event.origin !== "null") return;
        report.box = event.data;
        report.after = [box.clientWidth, box.clientHeight];
      });
      document.body.append(box);
      report.size = [box.clientWidth, box.clientHeight];
    };
  } else if (location.pathname === "/second") {
    report.shared = parent.frames[0].document.querySelector("article").textContent;
  } else if (location.pathname === "/other") {
    report.firstSeparate = separate(parent.frames[0]);
  }
  setInterval(() => parent.postMessage(`tick:${location.hash.slice(1)}`, reader), 30);
}
