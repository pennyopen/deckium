// SPDX-License-Identifier: MPL-2.0
// The default browser may reuse a window, including one on another desktop.
// Wait for the recipient instead of guessing from the stacking order.
const deadline = Date.now() + 8000;
let done = false;
function focusBrowser(window) {
    if (done || Date.now() >= deadline) return;
    done = true;
    window.minimized = false;
    workspace.activeWindow = window;
}
function watchBrowser(window) {
    if (!window.normalWindow || window.skipTaskbar) return;
    const matches = [window.desktopFileName, window.resourceClass].some(
        value => String(value).toLowerCase().replace(/\.desktop$/, "") === browserId
    );
    if (!matches) return;
    window.demandsAttentionChanged.connect(() => {
        if (window.demandsAttention) focusBrowser(window);
    });
    window.captionChanged.connect(() => {
        if (/wikipedia/i.test(window.caption)) focusBrowser(window);
    });
    return true;
}
for (const window of workspace.windowList()) watchBrowser(window);
workspace.windowAdded.connect(window => {
    if (watchBrowser(window)) focusBrowser(window);
});
