const ENDPOINT = "http://127.0.0.1:47621/event";

let lastKey = "";
let cachedTabCount = null;

async function getTabCount() {
  if (cachedTabCount === null) {
    try {
      const tabs = await chrome.tabs.query({});
      cachedTabCount = tabs.length;
    } catch {
      return undefined;
    }
  }
  return cachedTabCount;
}

async function getWindowState(windowId) {
  if (windowId === undefined || windowId === chrome.windows.WINDOW_ID_NONE) {
    return undefined;
  }
  try {
    const win = await chrome.windows.get(windowId);
    return win.state || undefined;
  } catch {
    return undefined;
  }
}

chrome.tabs.onCreated.addListener(() => {
  if (cachedTabCount !== null) cachedTabCount += 1;
});

chrome.tabs.onRemoved.addListener(() => {
  if (cachedTabCount !== null && cachedTabCount > 0) cachedTabCount -= 1;
});

async function sendTab(tab) {
  if (!tab || tab.incognito || !tab.url) return;
  if (!tab.url.startsWith("http://") && !tab.url.startsWith("https://")) return;

  const title = tab.title || "";
  const audible = Boolean(tab.audible);
  const muted = Boolean(tab.mutedInfo && tab.mutedInfo.muted);
  const pinned = Boolean(tab.pinned);
  const grouped = typeof tab.groupId === "number" && tab.groupId !== -1;
  const [tabs, win_state] = await Promise.all([
    getTabCount(),
    getWindowState(tab.windowId),
  ]);

  const key = `${tab.url}|${title}|${audible}|${muted}|${pinned}|${grouped}|${tabs ?? ""}|${win_state ?? ""}`;
  if (key === lastKey) return;

  const { token } = await chrome.storage.local.get("token");
  if (!token) return;

  lastKey = key;

  try {
    await fetch(ENDPOINT, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        "X-TimeRust-Token": token,
      },
      body: JSON.stringify({
        url: tab.url,
        title,
        audible,
        muted,
        pinned,
        grouped,
        tabs,
        win_state,
      }),
    });
  } catch {
    // Daemon not running — ignore silently.
  }
}

async function sendActiveTab() {
  const [tab] = await chrome.tabs.query({ active: true, lastFocusedWindow: true });
  await sendTab(tab);
}

chrome.tabs.onActivated.addListener(async ({ tabId }) => {
  try {
    const tab = await chrome.tabs.get(tabId);
    await sendTab(tab);
  } catch {
    // Tab may have closed.
  }
});

chrome.tabs.onUpdated.addListener(async (_tabId, changeInfo, tab) => {
  if (!tab.active) return;
  if (
    changeInfo.url ||
    changeInfo.status === "complete" ||
    typeof changeInfo.audible === "boolean" ||
    typeof changeInfo.pinned === "boolean" ||
    typeof changeInfo.groupId === "number" ||
    changeInfo.mutedInfo
  ) {
    await sendTab(tab);
  }
});

chrome.windows.onFocusChanged.addListener(async (windowId) => {
  if (windowId === chrome.windows.WINDOW_ID_NONE) return;
  await sendActiveTab();
});
