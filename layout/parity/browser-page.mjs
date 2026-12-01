import { existsSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";

const cache = join(homedir(), ".cache", "ms-playwright");
const paths = process.env.EXACT_CORPUS_CHROME ? [process.env.EXACT_CORPUS_CHROME] : [
    "chrome-headless-shell", "chromium", "google-chrome",
    ...(existsSync(cache) ? readdirSync(cache) : []).filter(p => p.startsWith("chromium_headless_shell-"))
        .map(p => join(cache, p, "chrome-headless-shell-linux64", "chrome-headless-shell")),
];
const pin = "Google Chrome for Testing 156.0.8078.4";
const chrome = paths.find(p => Bun.which(p) && Bun.spawnSync([p, "--version"]).stdout.toString().trim() === pin);
if (!chrome) throw new Error("Set EXACT_CORPUS_CHROME to the pinned browser");

export function readings(html, options = []) {
    const dir = mkdtempSync(join(tmpdir(), "layout-page-"));
    try {
        const page = join(dir, "page.html");
        writeFileSync(page, html);
        const result = Bun.spawnSync([chrome, "--no-sandbox", "--disable-gpu", "--window-size=800,600", ...options, "--dump-dom", "--user-data-dir=" + dir, "file://" + page]);
        const readings = result.stdout.toString().match(/<pre id="readings">([^<]+)<\/pre>/);
        if (result.exitCode || !readings) throw new Error("The browser did not return page observations");
        return readings[1];
    } finally {
        rmSync(dir, {recursive: true, force: true});
    }
}

if (import.meta.main) console.log(process.argv.includes("--probe") ? pin : readings(await Bun.stdin.text()));
