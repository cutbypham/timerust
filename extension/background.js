const ENDPOINT = "http://127.0.0.1:47621/event";

let lastSentUrl = "";
let lastSentTitle = "";

async function sendTab(tab) {
  if (!tab || tab.incognito || !tab.url) return;
  if (!tab.url.startsWith("http://") && !tab.url.startsWith("https://")) return;

  const title = tab.title || "";
  if (tab.url === lastSentUrl && title === lastSentTitle) return;

  const { token } = await chrome.storage.local.get("token");
  if (!token) return;

  lastSentUrl = tab.url;
  lastSentTitle = title;

  try {
    await fetch(ENDPOINT, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        "X-TimeRust-Token": token,
      },
      body: JSON.stringify({ url: tab.url, title }),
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
  if (changeInfo.url || changeInfo.status === "complete") {
    await sendTab(tab);
  }
});

chrome.windows.onFocusChanged.addListener(async (windowId) => {
  if (windowId === chrome.windows.WINDOW_ID_NONE) return;
  await sendActiveTab();
});
