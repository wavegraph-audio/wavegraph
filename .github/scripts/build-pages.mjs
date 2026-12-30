import { execFileSync } from "node:child_process";
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { json } from "node:stream/consumers";
import { catalog, render } from "./releases.mjs";

const apps = JSON.parse(readFileSync(".github/apps.json", "utf8"));
const repo = process.env.GITHUB_REPOSITORY || "wavegraph-audio/wavegraph";
const published = await json(process.stdin);
const releases = catalog(apps, published, repo, tag =>
  execFileSync("gh", ["api", `repos/${repo}/commits/${tag}`, "--jq", ".sha"], { encoding: "utf8" }).trim()
);
writeFileSync("releases.json", JSON.stringify(releases, null, 2) + "\n");

// Render the disposable Pages checkout before the build adds generated rustdoc.
function renderDirectory(dir) {
  for (const file of readdirSync(dir, { withFileTypes: true })) {
    if (file.name.startsWith(".")) continue;
    const path = dir + "/" + file.name;
    if (file.isDirectory()) {
      renderDirectory(path);
    } else if (file.isFile() && path.endsWith(".html")) {
      const source = readFileSync(path, "utf8");
      const page = render(source, releases);
      if (page !== source) writeFileSync(path, page);
    }
  }
}
renderDirectory(".");
