// opencode-limit-proxy.mjs
// Node 18+. Header-injecting, key- and egress-rotating proxy for OpenCode Zen free models.
// Run: node opencode-limit-proxy.mjs     (or double-click start-proxy.cmd)
// Env: PORT=8787  UPSTREAM=https://opencode.ai/zen/v1  OPENCODE_KEYS=k1,k2  EGRESS_PROXIES=http://u:p@host:port  COOLDOWN_MS=60000
import http from "node:http";
import { existsSync, readFileSync } from "node:fs";
import { Readable } from "node:stream";

const UPSTREAM = (process.env.UPSTREAM ?? "https://opencode.ai/inference/openai/v1").replace(/\/+$/, "");
const PORT = Number(process.env.PORT ?? 8787);
const COOLDOWN_MS = Number(process.env.COOLDOWN_MS ?? 60_000);
const BAD_KEY_COOLDOWN_MS = 30 * 60_000;

function readList(envName, fileName) {
  const fromEnv = (process.env[envName] ?? "").split(",").map(s => s.trim()).filter(Boolean);
  if (fromEnv.length) return fromEnv;
  if (existsSync(fileName)) {
    const parsed = JSON.parse(readFileSync(fileName, "utf8"));
    return Array.isArray(parsed) ? parsed.map(s => String(s).trim()).filter(Boolean) : [];
  }
  return [];
}

const keys = readList("OPENCODE_KEYS", "keys.json");
const proxies = readList("EGRESS_PROXIES", "proxies.json");

// Use undici's own fetch alongside its ProxyAgent: Node's global fetch can be a
// different undici build and then rejects the agent ("invalid onRequestStart method").
const undici = proxies.length ? await import("undici").catch(() => null) : null;
if (proxies.length && !undici) {
  console.error("proxies.json is non-empty but undici is missing: run  npm i undici");
  process.exit(1);
}
const ProxyAgent = undici?.ProxyAgent;
const fetchUpstream = undici?.fetch ?? fetch;

// Each slot = one key paired with one egress; shorter list cycles.
const slotCount = Math.max(keys.length, proxies.length, 1);
const slots = Array.from({ length: slotCount }, (_, i) => {
  const proxy = proxies.length ? proxies[i % proxies.length] : null;
  return {
    key: keys.length ? keys[i % keys.length] : null,
    proxy,
    agent: proxy ? new ProxyAgent(proxy) : null,
    readyAt: 0,
    failures: 0,
  };
});

let cursor = 0;

function pickSlot(exclude) {
  const now = Date.now();
  for (let i = 0; i < slots.length; i++) {
    const s = slots[(cursor + i) % slots.length];
    if (exclude.has(s) || s.readyAt > now) continue;
    cursor = (cursor + i + 1) % slots.length;
    return s;
  }
  let best = null;
  for (const s of slots) {
    if (exclude.has(s)) continue;
    if (!best || s.readyAt < best.readyAt) best = s;
  }
  return best;
}

function cooldownFrom(res) {
  const ra = res.headers.get("retry-after");
  if (!ra) return COOLDOWN_MS;
  const secs = Number(ra);
  if (Number.isFinite(secs)) return Math.max(0, secs * 1000);
  const date = new Date(ra).getTime();
  return Number.isFinite(date) ? Math.max(0, date - Date.now()) : COOLDOWN_MS;
}

// Hop-by-hop + credentials we rewrite ourselves.
const STRIP = new Set([
  "host", "connection", "keep-alive", "proxy-connection", "transfer-encoding", "te", "upgrade",
  "content-length", "accept-encoding", "authorization", "x-api-key",
  "user-agent", "x-opencode-client",
]);

// Last 429 seen from upstream, replayed while every slot is cooling so clients
// see the real quota error and Retry-After instead of an opaque 502.
let lastQuota = null;
let lastErrorResponse = null;

function forwardableHeaders(headers) {
  const out = {};
  for (const [k, v] of headers) {
    const lk = k.toLowerCase();
    if (["content-encoding", "content-length", "transfer-encoding", "connection"].includes(lk)) continue;
    out[k] = v;
  }
  return out;
}

const server = http.createServer(async (req, res) => {
  try {
    const parts = [];
    for await (const c of req) parts.push(c);
    const body = Buffer.concat(parts);

    if (lastQuota && slots.every(s => s.readyAt > Date.now())) {
      const wait = Math.ceil((Math.min(...slots.map(s => s.readyAt)) - Date.now()) / 1000);
      res.writeHead(429, { ...lastQuota.headers, "retry-after": String(Math.max(1, wait)) });
      res.end(lastQuota.body);
      return;
    }

    const tried = new Set();
    let lastError = null;

    for (let attempt = 0; attempt < slots.length; attempt++) {
      const slot = pickSlot(tried);
      if (!slot) break;
      tried.add(slot);

      const headers = new Headers();
      for (const [k, v] of Object.entries(req.headers)) {
        if (v == null || STRIP.has(k.toLowerCase())) continue;
        headers.set(k, Array.isArray(v) ? v.join(", ") : v);
      }
      // Mandatory for the Zen free tier: it rejects anything that does not look like OpenCode.
      // Keep the caller's v2 identity (User-Agent opencode/latest/..., x-opencode-client: cli,
      // trace/session/project headers): since OpenCode 2 the gateway fingerprints them.
      headers.set("user-agent", req.headers["user-agent"] || "opencode");
      headers.set("x-opencode-client", req.headers["x-opencode-client"] || "terminal");
      if (slot.key) {
        headers.set("authorization", `Bearer ${slot.key}`);
        headers.set("x-api-key", slot.key);
      } else {
        headers.set("authorization", "Bearer public");
      }

      let upstream;
      try {
        upstream = await fetchUpstream(UPSTREAM + req.url, {
          method: req.method,
          headers,
          body: ["GET", "HEAD"].includes(req.method) ? undefined : body,
          ...(slot.agent ? { dispatcher: slot.agent } : {}),
        });
      } catch (err) {
        slot.failures++;
        slot.readyAt = Date.now() + Math.min(COOLDOWN_MS, 2_000 * slot.failures);
        lastError = String(err);
        continue;
      }

      if (upstream.status === 429 || upstream.status === 401 || upstream.status === 403) {
        const text = await upstream.text().catch(() => "");
        slot.failures++;
        slot.readyAt = Date.now() + (upstream.status === 429 ? cooldownFrom(upstream) : BAD_KEY_COOLDOWN_MS);
        lastError = `${upstream.status}: ${text.slice(0, 200)}`;
        if (upstream.status === 429) {
          lastQuota = { headers: forwardableHeaders(upstream.headers), body: text };
        } else {
          lastErrorResponse = { status: upstream.status, headers: forwardableHeaders(upstream.headers), body: text };
        }
        continue;
      }

      slot.failures = 0;
      lastQuota = null;
      res.writeHead(upstream.status, forwardableHeaders(upstream.headers));
      if (upstream.body) Readable.fromWeb(upstream.body).pipe(res);
      else res.end();
      return;
    }

    if (lastQuota) {
      res.writeHead(429, lastQuota.headers);
      res.end(lastQuota.body);
      return;
    }
    if (lastErrorResponse) {
      res.writeHead(lastErrorResponse.status, lastErrorResponse.headers);
      res.end(lastErrorResponse.body);
      return;
    }
    res.writeHead(502, { "content-type": "application/json" });
    res.end(JSON.stringify({ error: "all slots cooling or failed", detail: lastError }));
  } catch (err) {
    res.writeHead(500, { "content-type": "application/json" });
    res.end(JSON.stringify({ error: String(err) }));
  }
});

server.listen(PORT, "127.0.0.1", () => {
  console.log(`opencode-limit-proxy on http://127.0.0.1:${PORT} -> ${UPSTREAM}`);
  console.log(`${slots.length} slot(s): ${keys.length} key(s), ${proxies.length} egress proxy(ies)`);
});
