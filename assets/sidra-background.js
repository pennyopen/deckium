// SPDX-License-Identifier: MPL-2.0
// Loaded only while Deckium starts Sidra for a playlist. Never touch existing
// windows. Expire even if the controller exits before it can unload the script.
const deadline = Date.now() + 45000;
let sidraPid = null;
function minimizeSidra(window) {
    if (Date.now() >= deadline) {
        workspace.windowAdded.disconnect(minimizeSidra);
        return;
    }
    if (String(window.resourceClass).toLowerCase() !== "sidra" ||
        (!window.normalWindow && !window.splash) ||
        (sidraPid !== null && window.pid !== sidraPid)) {
        return;
    }
    sidraPid = window.pid;
    if (window.minimizable) {
        window.minimized = true;
    }
    // Electron's fixed-size splash can be a normal Wayland window.
    // KWin spells its resizable property "resizeable".
    if (window.normalWindow && window.resizeable && !window.skipTaskbar) {
        workspace.windowAdded.disconnect(minimizeSidra);
    }
}
workspace.windowAdded.connect(minimizeSidra);
