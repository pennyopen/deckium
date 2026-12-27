// SPDX-License-Identifier: MPL-2.0
// Send application identifiers only. No window titles or document names.
function report() {
    const w = workspace.activeWindow;
    callDBus("org.freedesktop.DBus", "/org/freedesktop/DBus",
        "org.freedesktop.DBus", "NameHasOwner", destination, function(alive) {
            if (!alive) {
                workspace.windowActivated.disconnect(report);
                callDBus("org.kde.KWin", "/Scripting", "org.kde.kwin.Scripting",
                    "unloadScript", watcher);
                return;
            }
            if (workspace.activeWindow !== w) return;
            callDBus(destination, "/Deckium", "org.deckium.Focus", "Changed",
                w ? String(w.resourceClass) : "",
                w ? String(w.resourceName) : "",
                w ? String(w.desktopFileName) : "");
        });
}
workspace.windowActivated.connect(report);
report();
