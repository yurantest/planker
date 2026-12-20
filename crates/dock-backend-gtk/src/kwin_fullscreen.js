/* Embedded KWin helper.
 * KWin 6 exposes the managed windows through workspace.stackingOrder.
 * Older KWin versions may expose windowList()/clientList().
 * Only the real fullScreen property is considered; maximized windows are ignored.
 */
var plankerTrackedWindows = [];
var plankerLastFullscreen = null;

function plankerPublishFullscreen() {
    var active = null;
    var fullscreen = false;
    try {
        active = workspace.activeWindow;
        fullscreen = !!(active && active.fullScreen);
    } catch (e) {
        print("Planker fullscreen: cannot read active KWin window: " + e);
        return;
    }

    // Avoid flooding the session bus; publish only state transitions.
    if (plankerLastFullscreen === fullscreen) return;
    plankerLastFullscreen = fullscreen;
    print("Planker fullscreen: active=" + !!active + " fullscreen=" + fullscreen);
    callDBus(
        "org.planker.Dock",
        "/org/planker/Dock",
        "org.planker.Dock",
        "SetFullscreen",
        fullscreen
    );
}

function plankerTrackWindow(win) {
    if (!win || plankerTrackedWindows.indexOf(win) !== -1) return;
    plankerTrackedWindows.push(win);
    try {
        win.fullScreenChanged.connect(plankerPublishFullscreen);
    } catch (e) {
        print("Planker fullscreen: cannot subscribe to fullScreenChanged: " + e);
    }
}

function plankerGetInitialWindows() {
    // KWin 6 API (documented WorkspaceWrapper property).
    try {
        if (workspace.stackingOrder !== undefined) {
            return workspace.stackingOrder;
        }
    } catch (e) {
        print("Planker fullscreen: stackingOrder unavailable: " + e);
    }

    // Compatibility with older KWin scripting APIs.
    try {
        if (typeof workspace.windowList === "function") return workspace.windowList();
        if (typeof workspace.clientList === "function") return workspace.clientList();
    } catch (e) {
        print("Planker fullscreen: legacy window list unavailable: " + e);
    }
    return [];
}

var initialWindows = plankerGetInitialWindows();
for (var i = 0; i < initialWindows.length; ++i) {
    plankerTrackWindow(initialWindows[i]);
}

if (workspace.windowAdded) {
    workspace.windowAdded.connect(function (win) {
        plankerTrackWindow(win);
        plankerPublishFullscreen();
    });
}
if (workspace.windowRemoved) {
    workspace.windowRemoved.connect(plankerPublishFullscreen);
}
if (workspace.windowActivated) {
    workspace.windowActivated.connect(plankerPublishFullscreen);
}

// Initial state, including the case where Planker starts while a video/game
// is already fullscreen.
plankerPublishFullscreen();
