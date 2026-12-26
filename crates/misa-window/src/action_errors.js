// Inline validation stays beside the field. Action failures stay in this
// window until dismissed, even when the originating page has closed.
const card = document.createElement("aside");
card.setAttribute("aria-label", "Misa errors");
card.style.cssText = "position:fixed;inset:14px 14px auto auto;z-index:2147483647;max-width:min(360px,calc(100vw - 28px));background:var(--popover,Canvas);color:var(--popover-foreground,CanvasText);border:1px solid var(--border,GrayText);border-radius:12px;padding:12px 14px;box-shadow:0 6px 24px #0002;font:13px/1.45 system-ui;overflow-wrap:anywhere";
const title = document.createElement("strong");
const message = document.createElement("div");
message.setAttribute("role","alert");
message.style.cssText = "margin-top:4px;max-height:55vh;overflow:auto;white-space:pre-wrap";
const close = document.createElement("button");
close.textContent = "Dismiss";
close.style.cssText = "float:right;margin-left:16px;cursor:pointer;text-decoration:underline";
card.append(close, title, message);
const pending = [];
function draw() {
    if (!pending.length) { card.remove(); return; }
    title.textContent = pending.length > 1 ? "Misa · " + pending.length + " errors" : "Misa";
    message.textContent = pending[0];
    if (!card.isConnected) document.body.append(card);
}
close.onclick = () => { pending.shift(); draw(); };
function report(text) {
    pending.push(text);
    if (pending.length === 1) draw();
    else title.textContent = "Misa · " + pending.length + " errors";
}

// Some errors originate locally, before a request can be sent.
const selector = "[data-misa-error]";
const changed = new Set();
function collect(node) {
    if (card.contains(node)) return;
    const el = node.nodeType === 1 ? node : node.parentElement;
    if (!el) return;
    const alert = el.closest(selector);
    if (alert) changed.add(alert);
    el.querySelectorAll(selector).forEach(item => changed.add(item));
}
new MutationObserver(records => {
    for (const record of records) {
        if (record.type === "characterData") collect(record.target);
        record.addedNodes.forEach(collect);
    }
    for (const el of changed) {
        const text = el.textContent.trim();
        if (!text || !el.isConnected || !el.getClientRects().length) continue;
        if (!pending.some(error => text.includes(error) || error.includes(text))) report(text);
    }
    changed.clear();
}).observe(document.body, {subtree:true, childList:true, characterData:true});

while (true) {
    const error = await dioxus.recv();
    if (typeof error !== "string") break;
    report(error);
}
