// Stable tags sort by numeric version within one package. Build metadata
// has no SemVer precedence, so prefer the later publication in a tie.
const stable = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:\+[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*)?$/;

function newestFirst(a, b) {
  for (let i = 1; i <= 3; i++) {
    const order = b.parts[i].length - a.parts[i].length || b.parts[i].localeCompare(a.parts[i]);
    if (order) return order;
  }
  return b.release.published_at.localeCompare(a.release.published_at);
}

function filenames(kind, pkg, version) {
  const base = `${pkg}-${version}`;
  switch (kind) {
    case "groovebox":
      return { firmware: base + ".fwsc", binary: base + ".bin" };
    case "player":
      return { firmware: base + ".fwsc" };
    case "desktop":
      return {
        macArm: base + "-aarch64-apple-darwin.zip",
        macIntel: base + "-x86_64-apple-darwin.zip",
        windows: base + "-x86_64-pc-windows-msvc.zip",
        linux: base + "-x86_64-unknown-linux-gnu.tar.gz",
      };
    case "plugin":
      return { zip: pkg + ".zip", wasm: pkg + ".wasm" };
    default:
      throw new Error(`Unknown release kind: ${kind}`);
  }
}

export function selectRelease({ package: pkg, kind, pin }, releases) {
  const prefix = pkg + "/v";
  const candidates = [];
  for (const release of releases) {
    if (release.draft || release.prerelease || !release.published_at) continue;
    if (!release.tag_name.startsWith(prefix)) continue;
    const version = release.tag_name.slice(prefix.length);
    const parts = stable.exec(version);
    if (parts && (pin === undefined || pin === version)) {
      candidates.push({ release, version, parts });
    }
  }

  for (const { release, version } of candidates.sort(newestFirst)) {
    const files = { checksums: "SHA256SUMS", ...filenames(kind, pkg, version) };
    const uploaded = new Map(release.assets.filter(asset => asset.state === "uploaded")
      .map(asset => [asset.name, asset.browser_download_url]));
    const missing = Object.values(files).filter(name => !uploaded.get(name));
    if (missing.length) {
      console.warn(`Skipping ${release.tag_name}, missing ${missing.join(", ")}`);
      continue;
    }

    const links = { version, tag: release.tag_name, release: release.html_url };
    for (const [key, name] of Object.entries(files)) links[key] = uploaded.get(name);
    // Older FM-1 releases predate the separate Extended firmware archive.
    const extended = uploaded.get(`${pkg}-${version}-extended.zip`);
    if (kind === "groovebox" && extended) links.extended = extended;
    return links;
  }
  throw new Error(`No complete stable release for ${pkg} (${pin ?? "latest"})`);
}

export function catalog(apps, releases, repo, resolveCommit) {
  const result = {};
  for (const [key, app] of Object.entries(apps)) {
    const entry = selectRelease(app, releases);
    // GitHub's target_commitish can be "main". Resolve the tag itself so
    // the manual and emulator provenance stay tied to the actual build.
    const commit = resolveCommit(entry.tag);
    if (!/^[0-9a-f]{40}$/.test(commit)) throw new Error(`Invalid commit for ${entry.tag}`);
    const root = `https://github.com/${repo}`;
    entry.commit = commit;
    entry.manual = `${root}/tree/${commit}/${app.package}`;
    if (entry.firmware) entry.install = `${root}/blob/${commit}/${app.package}/INSTALL.md`;
    result[key] = entry;
  }
  return result;
}

// Only simple string lookups in HTML text and quoted attributes.
export function render(html, releases) {
  const output = html.replace(/\{\{\s*(\w+)\.(\w+)\s*\}\}/g, (token, app, key) => {
    const value = releases[app]?.[key];
    if (typeof value !== "string" || !value) throw new Error(`Unknown release field: ${token}`);
    return value.replaceAll("&", "&amp;").replaceAll('"', "&quot;").replaceAll("'", "&#39;")
      .replaceAll("<", "&lt;").replaceAll(">", "&gt;");
  });
  if (output.includes("{{")) throw new Error("Malformed release field");
  return output;
}
