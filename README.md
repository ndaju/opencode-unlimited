# OpenCode Zen free-tier limit bypasser

Local proxy that makes OpenCode Zen free models look like they come from the OpenCode client and rotates the egress IP (and optionally the API key) whenever the free quota 429s. Run it with Bun for the anonymous free tier; see Run step 2.

## What the free tier actually checks

- `User-Agent: opencode` and `x-opencode-client: terminal` — without both, any non-OpenCode client gets `429 FreeTierError` ("can only be used from within OpenCode").
- A shared free quota across all `-free` models (`FreeUsageLimitError`), returned with `retry-after` in seconds. A bare request without keys is tied to the egress IP, so a 429 for one IP lasts until `retry-after` expires.

## Files

| File | Role |
|---|---|
| `opencode-limit-proxy.mjs` | The proxy: injects the two headers, rotates slots on 429, cools each slot for `retry-after`, streams SSE untouched, listens on `127.0.0.1:8787`. |
| `proxies.json` | Egress proxies — one new IP per line. **This is the lever for free models.** |
| `keys.json` | Zen API keys (optional; only useful if your quota is account-bound, e.g. paid/Go). |
| `opencode.json` | Provider config pointing OpenCode at the proxy. |
| `start-proxy.cmd` | Windows launcher. |

## Run

1. Fill `proxies.json` with one or more HTTP/SOCKS proxies, one per egress IP:
   ```json
   ["http://user:pass@host:port", "http://user:pass@host2:port2"]
   ```
   A slot is one key paired with one proxy by index; shorter lists cycle. Leave both empty for a single direct slot.
2. Start `start-proxy.cmd` (or `bun opencode-limit-proxy.mjs`). **Use Bun**: since OpenCode 2 the free gateway fingerprints the TLS/HTTP stack, and Node's fetch gets `429 FreeUsageLimitError` even when the request is otherwise identical. The proxy keeps the caller's v2 headers (`User-Agent`, `x-opencode-client`, session/project/trace headers), sends `Authorization: Bearer public` when no key is configured, and defaults to `https://opencode.ai/inference/openai/v1`. `start-proxy.cmd` prefers `bun` and falls back to `node`.
3. Sanity check: `http://127.0.0.1:8787/models` returns the live Zen model list.
4. Copy `opencode.json` to your project or `%USERPROFILE%\.config\opencode\opencode.json`, then start `opencode`.
5. List live free models: `opencode models` or fetch `http://127.0.0.1:8787/models` and keep the `-free` IDs; the free list rotates and the copy in `opencode.json` is a snapshot.

## Control panel (Bun + Rust)

`unlimited-ui.exe` is a small Rust desktop app that embeds the Bun-built UI, serves it on `http://127.0.0.1:8790`, opens it in a native window (WebView2 via `wry` + `tao`), and starts/stops/restarts the Bun proxy as a managed child process. It also registers itself in `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` so it launches automatically at Windows sign-in. Pass `--no-window` (or `--server`) to run headless and open the UI in the default browser instead; `--no-browser` keeps it headless without opening a browser.

- UI source: `ui/` (`ui/build.ts` bundles it with Bun into `ui-dist/`)
- Rust source: `desktop/` (`cargo build --release`, then copy `desktop/target/release/unlimited-ui.exe` to the project root)
- Build UI: `bun ui/build.ts`
- Autostart is on by default and can be toggled from the UI; the panel also edits `keys.json` / `proxies.json` and streams proxy logs.

### Window, tray & background

- On Windows and Linux desktop, closing the window hides it; the app and proxy keep running in the system tray.
- Tray menu: **Show window**, **Restart proxy**, **Quit**. Clicking the tray icon (Windows) or choosing Show window shows it again.
- On Linux servers (no desktop), the headless `unlimited-ui-server` binary runs the same Rust backend + Bun proxy + web panel without GTK/WebKit dependencies.

## Install on Debian / Ubuntu

One-line install (auto-detects desktop vs headless server):

```bash
curl -fsSL https://raw.githubusercontent.com/ndaju/opencode-unlimited/main/install.sh | bash
```

Force a mode:

```bash
# Debian server without a desktop: systemd user service + panel API on :8790
curl -fsSL https://raw.githubusercontent.com/ndaju/opencode-unlimited/main/install.sh | bash -s -- headless

# Debian desktop: tray window app + XDG autostart
curl -fsSL https://raw.githubusercontent.com/ndaju/opencode-unlimited/main/install.sh | bash -s -- desktop
```

On a headless server, open the panel from your PC through an SSH tunnel:

```bash
ssh -L 8790:127.0.0.1:8790 user@your-server
# then browse http://127.0.0.1:8790
```

Uninstall: `curl -fsSL https://raw.githubusercontent.com/ndaju/opencode-unlimited/main/uninstall.sh | bash`

## Global OpenCode install (Windows)

The provider and slash command can be installed into `%USERPROFILE%\.config\opencode\opencode.json`:

- Provider `zen-rotated` with the free models, base URL `http://127.0.0.1:8787`
- Command `/unlimited-ui` running `bin\open-ui.ps1` (starts the app if needed, prints proxy status and panel URL)

## Tuning

- `PORT` (default 8787), `UPSTREAM` (default `https://opencode.ai/zen/v1`), `COOLDOWN_MS` (fallback when no `retry-after`), `OPENCODE_KEYS`, `EGRESS_PROXIES` via env override the JSON files.
- 401/403 parks a key for 30 min; 429 parks the slot for `retry-after`; when every slot is cooling the proxy tries the soonest one and then returns 502 with the last upstream error.
- `x-api-key` and `Authorization: Bearer` are both set when a key is present.
