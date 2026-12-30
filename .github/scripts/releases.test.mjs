import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { catalog, render, selectRelease } from "./releases.mjs";

const apps = JSON.parse(readFileSync(new URL("../apps.json", import.meta.url)));
// Exercise automatic selection even if a live release is temporarily pinned.
for (const app of Object.values(apps)) delete app.pin;
const repo = "wavegraph-audio/wavegraph";
const root = "https://github.com/" + repo;

function release(version, app = apps.djfm) {
  const tag = app.package + "/v" + version;
  const base = app.package + "-" + version;
  const files = ["SHA256SUMS"];
  if (app === apps.vibefm) {
    files.push("wavegraph-vibefm.wasm", "wavegraph-vibefm.zip");
  } else if (app === apps.dj || app === apps.wg338) {
    for (const suffix of ["aarch64-apple-darwin.zip", "x86_64-apple-darwin.zip",
      "x86_64-pc-windows-msvc.zip", "x86_64-unknown-linux-gnu.tar.gz"]) files.push(base + "-" + suffix);
  } else {
    files.push(base + ".fwsc");
    if (app === apps.fm1) files.push(base + ".bin");
  }
  return {
    tag_name: tag, target_commitish: "main", html_url: root + "/releases/tag/" + tag,
    draft: false, prerelease: false, published_at: "2026-12-29T12:00:00Z",
    assets: files.map(name => ({
      name, state: "uploaded", browser_download_url: root + "/releases/download/" + tag + "/" + name,
    })),
  };
}

test("select the highest stable version per package, regardless of API order", () => {
  const uploads = [
    release("0.9.9"), release("0.10.0"), release("0.1.0"), release("1.0.0", apps.dj),
    { ...release("2.0.0"), draft: true }, { ...release("3.0.0"), prerelease: true },
    release("4.0.0-rc.1"), release("5.0.0+bad_tag"), release("06.0.0"),
  ];
  assert.equal(selectRelease(apps.djfm, uploads).version, "0.10.0");
  const rebuild = { ...release("0.10.0+build.2"), published_at: "2026-12-30T12:00:00Z" };
  assert.equal(selectRelease(apps.djfm, [...uploads, rebuild]).version, "0.10.0+build.2");
});

test("a pin must match a complete stable release", t => {
  t.mock.method(console, "warn", () => {});
  const pin = { ...apps.djfm, pin: "0.3.0" };
  const previous = release("0.3.0");
  const latest = release("0.3.1");
  assert.equal(selectRelease(pin, [previous, latest]).version, "0.3.0");
  assert.throws(() => selectRelease(pin, [latest]), /No complete stable release/);
  latest.assets[1].state = "new";
  assert.equal(selectRelease(apps.djfm, [previous, latest]).version, "0.3.0");
  previous.assets.shift();
  assert.throws(() => selectRelease(pin, [previous]), /No complete stable release/);
});

test("FM-1 needs a raw image and DJFM only needs its hardware package", t => {
  t.mock.method(console, "warn", () => {});
  const fm1 = release("0.2.0", apps.fm1);
  const djfm = release("0.3.1");
  const tags = { [fm1.tag_name]: "a".repeat(40), [djfm.tag_name]: "b".repeat(40) };
  const entries = catalog({ fm1: apps.fm1, djfm: apps.djfm }, [fm1, djfm], repo, tag => tags[tag]);
  assert.equal(entries.fm1.binary, fm1.assets[2].browser_download_url);
  assert.equal(entries.djfm.binary, undefined);
  assert.equal(entries.djfm.checksums, djfm.assets[0].browser_download_url);
  assert.equal(entries.djfm.manual, root + "/tree/" + tags[djfm.tag_name] + "/wavegraph-djfm");
  assert.equal(render('<a href="{{ djfm.firmware }}">v{{ djfm.version }}</a>', entries),
    '<a href="' + djfm.assets[1].browser_download_url + '">v0.3.1</a>');
  const name = "wavegraph-fm1-0.2.0-extended.zip";
  fm1.assets.push({ name, state: "uploaded", browser_download_url: root + "/" + name });
  assert.equal(selectRelease(apps.fm1, [fm1]).extended, root + "/" + name);
  fm1.assets = fm1.assets.filter(asset => !asset.name.endsWith(".bin"));
  assert.throws(() => selectRelease(apps.fm1, [fm1]), /No complete stable release/);
});

test("desktop releases require every build and VIBEFM uses unversioned assets", t => {
  t.mock.method(console, "warn", () => {});
  for (const app of [apps.dj, apps.wg338]) {
    const previous = release("0.1.0", app);
    const partial = release("0.2.0", app);
    partial.assets.pop();
    const entry = selectRelease(app, [previous, partial]);
    assert.equal(entry.linux, previous.assets.at(-1).browser_download_url);
  }
  const plugin = release("1.0.0", apps.vibefm);
  assert.equal(selectRelease(apps.vibefm, [plugin]).zip, plugin.assets.at(-1).browser_download_url);
});

test("escape substituted HTML and reject unknown or malformed fields", () => {
  const data = { dj: { release: 'a&b"c' } };
  assert.equal(render("{{ dj.release }}", data), "a&amp;b&quot;c");
  assert.throws(() => render("{{ dj.relese }}", data), /Unknown/);
  assert.throws(() => render("{{ unknown.release }}", data), /Unknown/);
  assert.throws(() => render("{{ dj.release }", data), /Malformed/);
});
