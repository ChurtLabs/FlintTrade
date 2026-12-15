// Runs a built app in jsdom (a DOM in Node, not a real browser): lets the
// timer tick, types into the ticket and prints what it found. It needs the
// wasm-bindgen glue bundled into one classic script that sets the global
// `wasm_bindgen` (tools/check.sh does that with esbuild), because jsdom runs
// classic scripts in the page but not modules.
// Usage: node tools/check.mjs <glue.js> <app_bg.wasm> [snapshot.html]
// With a third argument it also saves the rendered page, without scripts,
// as a static HTML file that a browser can open at any width.
// Needs jsdom from npm. Exits 1 when a check fails.
import { readFileSync, writeFileSync } from "node:fs";
import { JSDOM } from "jsdom";

const [glue, wasm, snapshot] = process.argv.slice(2);
const dom = new JSDOM(
  '<!doctype html><html lang="en-IN"><head></head><body><div id="main"></div></body></html>',
  { runScripts: "dangerously", pretendToBeVisual: true, url: "http://localhost/" },
);
const { window } = dom;
const doc = window.document;
window.addEventListener("error", (event) => console.error("page error:", event.error));
const run = (code) => {
  const script = doc.createElement("script");
  script.textContent = code;
  doc.head.appendChild(script);
};
const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
window.spikeWasm = new Uint8Array(readFileSync(wasm));
// dx's release glue starts itself and fetches the .wasm; jsdom has no
// fetch, so hand it the bytes, which WebAssembly.instantiate takes as is.
window.fetch = async () => window.spikeWasm;
run(readFileSync(glue, "utf8"));
await sleep(100);
// Plain wasm-bindgen and Trunk glue wait to be started.
if (!doc.querySelector(".topbar")) run("wasm_bindgen.initSync({ module: spikeWasm });");
const text = (selector) => doc.querySelector(selector)?.textContent?.trim() ?? "";
let failed = 0;
const check = (name, ok, detail = "") => {
  console.log(`${ok ? "ok  " : "FAIL"} ${name}${detail ? `: ${detail}` : ""}`);
  if (!ok) failed += 1;
};

for (let i = 0; i < 50 && !doc.querySelector(".ticker"); i += 1) await sleep(20);
await sleep(200);
const firstTicks = text(".ticks");
const firstRow = text("tbody tr");
// How much of the DOM each tick touches: fine-grained updates should change
// only the text that moved.
const changes = { childList: 0, characterData: 0, attributes: 0 };
const observer = new window.MutationObserver((records) => {
  for (const record of records) changes[record.type] += 1;
});
observer.observe(doc.body, { subtree: true, childList: true, characterData: true, attributes: true });
await sleep(2600);
observer.disconnect();
const ticked = Number(text(".ticks").replace(/\D/g, "")) - Number(firstTicks.replace(/\D/g, ""));
const per = (n) => (ticked ? (n / ticked).toFixed(1) : "-");
console.log(
  `DOM changes per tick: ${per(changes.characterData)} text, ${per(changes.childList)} child-list, ${per(changes.attributes)} attribute`,
);
check("rendered the top bar", text(".topbar").includes("Demo"), text(".topbar"));
check("Live stays locked", text(".topbar").includes("Live locked"));
check("clock in IST", / IST$/.test(text(".clock")), text(".clock"));
check("timer ticks", firstTicks !== text(".ticks"), `${firstTicks} -> ${text(".ticks")}`);
check("ticking row updates", firstRow !== text("tbody tr"), `${firstRow} -> ${text("tbody tr")}`);
check("rupees in en-IN", /₹\d{1,2}(,\d{2})*,\d{3}\.\d{2}/.test(text("tfoot")), text("tfoot"));
check("Send is disabled", doc.querySelector("button.send")?.disabled === true);
check("Demo only note", text(".note").startsWith("Demo only"), text(".note"));
const lot = () => doc.querySelector(".panel dd")?.textContent ?? "";
check("lot check passes for 130", lot().includes("2 lots"), lot());
check("order confirmation in Demo", text(".confirm").includes("Demo"), text(".confirm"));
const quantity = doc.querySelectorAll(".form input")[1];
quantity.value = "100";
quantity.dispatchEvent(new window.Event("input", { bubbles: true }));
await sleep(100);
check("lot check fails for 100", lot().startsWith("Not a whole number"), lot());
check("no confirmation for odd lots", !doc.querySelector(".confirm"));
doc.querySelectorAll(".sides button")[1].dispatchEvent(new window.MouseEvent("click", { bubbles: true }));
await sleep(100);
check("sell asks for SPAN margin", text(".panel dl").includes("SPAN"), text(".panel dl"));
check("Greeks shown", text("main").includes("Delta"));
check("payoff table", doc.querySelectorAll(".panel table")[1]?.querySelectorAll("tr").length === 5);
if (snapshot) {
  for (const script of doc.querySelectorAll("script")) script.remove();
  const meta = '<meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">';
  writeFileSync(snapshot, `<!doctype html>\n${doc.documentElement.outerHTML.replace("<head>", `<head>${meta}`)}`);
}
window.close();
process.exit(failed ? 1 : 0);
