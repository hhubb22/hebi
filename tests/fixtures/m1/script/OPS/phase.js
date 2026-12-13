// SPDX-License-Identifier: CC0-1.0
const initial = navigator.epubReadingSystem;
document.addEventListener("DOMContentLoaded", () => {
  const system = navigator.epubReadingSystem;
  const body = document.body;
  body.dataset.atReady = String(!!system && initial === system);
  const button = document.querySelector("button");
  button.addEventListener("click", event => {
    body.dataset.mouse = String(event.isTrusted && event instanceof MouseEvent);
    body.dataset.stable = String(system === navigator.epubReadingSystem);
    const moon = document.getElementById("moon");
    if (moon) {
      moon.classList.add("lit");
      localStorage.setItem("phase", "full");
      sessionStorage.setItem("day", "15");
    } else {
      body.style.height = "440px";
    }
    document.getElementById("phase").textContent = "Full moon";
    document.getElementById("note").textContent = "Day 15 · Bright sky";
    button.textContent = "Day 15 of 29";
    button.disabled = true;
  });
  setInterval(() => top.postMessage("phase:tick", "*"), 40);
});
