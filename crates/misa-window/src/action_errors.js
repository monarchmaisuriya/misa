// Inline validation stays beside the field. Action failures stay in this
// window until dismissed, even when the originating page has closed.
const card = document.createElement("aside");
card.setAttribute("aria-label", "Misa errors");
card.className = "misa-errors";
const title = document.createElement("strong");
const message = document.createElement("div");
const close = document.createElement("button");
close.textContent = "Dismiss";
card.append(close, title, message);
const pending = [];
function draw() {
    if (!pending.length) { card.remove(); return; }
    title.textContent = pending.length > 1 ? "Misa · " + pending.length + " errors" : "Misa";
    // Inline failures already announce themselves beside the field.
    message.setAttribute("role", pending[0].inline ? "group" : "alert");
    message.textContent = pending[0].text;
    if (!card.isConnected) document.body.append(card);
}
close.onclick = () => { pending.shift(); draw(); };
function report(text, inline = false) {
    pending.push({text, inline});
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
        if (!pending.some(({text: error}) => text.includes(error) || error.includes(text))) report(text, true);
    }
    changed.clear();
}).observe(document.body, {subtree:true, childList:true, characterData:true});

while (true) {
    const error = await dioxus.recv();
    if (typeof error !== "string") break;
    report(error);
}
