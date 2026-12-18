interface Status {
  proxy_running: boolean;
  proxy_pid: number | null;
  proxy_port: number;
  ui_port: number;
  upstream: string;
  project_dir: string;
  keys: number;
  proxies: number;
  autostart: boolean;
  bun: boolean;
}

interface ConfigPayload {
  keys: string[];
  proxies: string[];
}

const $ = <T extends HTMLElement>(id: string): T => document.getElementById(id) as T;

const statusPill = $<HTMLDivElement>("statusPill");
const statusText = $<HTMLSpanElement>("statusText");
const statPid = $<HTMLElement>("statPid");
const statRuntime = $<HTMLSpanElement>("statRuntime");
const statSlots = $<HTMLElement>("statSlots");
const statKeys = $<HTMLSpanElement>("statKeys");
const statProxies = $<HTMLSpanElement>("statProxies");
const statEndpoint = $<HTMLElement>("statEndpoint");
const runtimeBadge = $<HTMLSpanElement>("runtimeBadge");
const metaUpstream = $<HTMLElement>("metaUpstream");
const metaProject = $<HTMLElement>("metaProject");
const autostartToggle = $<HTMLInputElement>("autostartToggle");
const keysInput = $<HTMLTextAreaElement>("keysInput");
const proxiesInput = $<HTMLTextAreaElement>("proxiesInput");
const logsEl = $<HTMLPreElement>("logs");
const footerStatus = $<HTMLSpanElement>("footerStatus");
const startBtn = $<HTMLButtonElement>("startBtn");
const stopBtn = $<HTMLButtonElement>("stopBtn");
const restartBtn = $<HTMLButtonElement>("restartBtn");
const saveBtn = $<HTMLButtonElement>("saveBtn");
const copyBtn = $<HTMLButtonElement>("copyBtn");
const clearLogsBtn = $<HTMLButtonElement>("clearLogsBtn");
const toast = $<HTMLDivElement>("toast");

let lastStatus: Status | null = null;
let logsClearedAt = "";

function showToast(message: string, kind: "ok" | "error" = "ok") {
  toast.textContent = message;
  toast.className = `toast show ${kind}`;
  window.setTimeout(() => {
    toast.className = "toast";
  }, 2600);
}

async function api<T>(path: string, init?: RequestInit): Promise<T> {
  const res = await fetch(path, {
    headers: { "content-type": "application/json" },
    ...init,
  });
  if (!res.ok) {
    const text = await res.text();
    throw new Error(text || `HTTP ${res.status}`);
  }
  return (await res.json()) as T;
}

function applyStatus(s: Status) {
  lastStatus = s;
  statusPill.className = `status-pill ${s.proxy_running ? "online" : "offline"}`;
  statusText.textContent = s.proxy_running ? "Proxy online" : "Proxy offline";
  statPid.textContent = s.proxy_pid ? `PID ${s.proxy_pid}` : s.proxy_running ? "External" : "—";
  statRuntime.textContent = s.bun ? "Bun runtime available" : "Bun not found in PATH";
  statSlots.textContent = String(Math.max(s.keys, s.proxies, 1));
  statKeys.textContent = String(s.keys);
  statProxies.textContent = String(s.proxies);
  statEndpoint.textContent = `127.0.0.1:${s.proxy_port}`;
  metaUpstream.textContent = s.upstream;
  metaUpstream.title = s.upstream;
  metaProject.textContent = s.project_dir;
  metaProject.title = s.project_dir;
  runtimeBadge.textContent = s.bun ? "Bun" : "Node fallback";
  if (document.activeElement !== autostartToggle) {
    autostartToggle.checked = s.autostart;
  }
  footerStatus.textContent = s.proxy_running
    ? `Proxy healthy on 127.0.0.1:${s.proxy_port}`
    : "Proxy stopped";
}

async function refreshStatus() {
  try {
    const s = await api<Status>("/api/status");
    applyStatus(s);
  } catch (err) {
    statusPill.className = "status-pill offline";
    statusText.textContent = "Backend unreachable";
    footerStatus.textContent = String(err);
  }
}

async function refreshConfig() {
  try {
    const c = await api<ConfigPayload>("/api/config");
    keysInput.value = c.keys.join("\n");
    proxiesInput.value = c.proxies.join("\n");
  } catch (err) {
    showToast("Could not load config: " + String(err), "error");
  }
}

async function refreshLogs() {
  try {
    const logs = await api<string[]>("/api/logs");
    const text = logs.join("\n");
    if (text !== logsEl.dataset.last) {
      logsEl.dataset.last = text;
      logsEl.textContent = text || "No log lines yet.";
      logsEl.scrollTop = logsEl.scrollHeight;
    }
  } catch {
    /* backend restarting */
  }
}

async function action(
  path: string,
  init: RequestInit,
  successMessage: string,
  btn?: HTMLButtonElement,
) {
  if (btn) btn.disabled = true;
  try {
    const s = await api<Status>(path, init);
    applyStatus(s);
    showToast(successMessage, "ok");
    await refreshLogs();
  } catch (err) {
    showToast(String(err), "error");
  } finally {
    if (btn) btn.disabled = false;
  }
}

startBtn.addEventListener("click", () =>
  action("/api/start", { method: "POST" }, "Proxy started", startBtn),
);
stopBtn.addEventListener("click", () =>
  action("/api/stop", { method: "POST" }, "Proxy stopped", stopBtn),
);
restartBtn.addEventListener("click", () =>
  action("/api/restart", { method: "POST" }, "Proxy restarted", restartBtn),
);

saveBtn.addEventListener("click", async () => {
  saveBtn.disabled = true;
  try {
    const payload: ConfigPayload = {
      keys: keysInput.value.split(/\r?\n/).map((v) => v.trim()).filter(Boolean),
      proxies: proxiesInput.value.split(/\r?\n/).map((v) => v.trim()).filter(Boolean),
    };
    const s = await api<Status>("/api/config", {
      method: "POST",
      body: JSON.stringify(payload),
    });
    applyStatus(s);
    showToast("Saved config, restarted proxy", "ok");
    await refreshLogs();
  } catch (err) {
    showToast(String(err), "error");
  } finally {
    saveBtn.disabled = false;
  }
});

autostartToggle.addEventListener("change", async () => {
  const enabled = autostartToggle.checked;
  try {
    const s = await api<Status>("/api/autostart", {
      method: "POST",
      body: JSON.stringify({ enabled }),
    });
    applyStatus(s);
    showToast(enabled ? "Auto-launch enabled" : "Auto-launch disabled", "ok");
  } catch (err) {
    autostartToggle.checked = !enabled;
    showToast(String(err), "error");
  }
});

copyBtn.addEventListener("click", async () => {
  const port = lastStatus?.proxy_port ?? 8787;
  try {
    await navigator.clipboard.writeText(`http://127.0.0.1:${port}`);
    showToast("Proxy URL copied", "ok");
  } catch {
    showToast(`http://127.0.0.1:${port}`, "ok");
  }
});

clearLogsBtn.addEventListener("click", () => {
  logsEl.dataset.last = "";
  logsEl.textContent = "Log view cleared (new lines will appear).";
});

refreshStatus();
refreshConfig();
refreshLogs();
window.setInterval(refreshStatus, 2000);
window.setInterval(refreshLogs, 1500);
