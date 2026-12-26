const input = document.getElementById("token");
const statusEl = document.getElementById("status");
const saveBtn = document.getElementById("save");

async function checkHealth() {
  try {
    const res = await fetch("http://127.0.0.1:47621/health");
    if (res.ok) {
      const data = await res.json();
      statusEl.textContent = `Daemon running (v${data.version})`;
    } else {
      statusEl.textContent = `Daemon error (${res.status})`;
    }
  } catch {
    statusEl.textContent = "Daemon not running";
  }
}

chrome.storage.local.get("token").then(({ token }) => {
  if (token) input.value = token;
  checkHealth();
});

saveBtn.addEventListener("click", async () => {
  const token = input.value.trim();
  await chrome.storage.local.set({ token });
  statusEl.textContent = token ? "Token saved — checking..." : "Token cleared";
  await checkHealth();
});
