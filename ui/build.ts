import { cpSync, mkdirSync, rmSync } from "node:fs";
import { join } from "node:path";

const root = import.meta.dir;
const outDir = join(root, "..", "ui-dist");

rmSync(outDir, { recursive: true, force: true });
mkdirSync(outDir, { recursive: true });

const result = await Bun.build({
  entrypoints: [join(root, "src", "main.ts")],
  outdir: outDir,
  target: "browser",
  minify: true,
  naming: "app.js",
});

if (!result.success) {
  for (const log of result.logs) console.error(log);
  process.exit(1);
}

cpSync(join(root, "index.html"), join(outDir, "index.html"));
cpSync(join(root, "src", "styles.css"), join(outDir, "style.css"));

console.log("UI built ->", outDir);
