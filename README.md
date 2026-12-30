# wavegraph.org

[wavegraph.org](https://wavegraph.org/) links to four apps. The FM-1 apps
each have a product page, an emulator, and a six-lesson field guide.

| App | Product | Emulator | Field guide |
| --- | --- | --- | --- |
| WaveGraph FM-1 | [/fm1/](https://wavegraph.org/fm1/) | [/fm1/demo/](https://wavegraph.org/fm1/demo/) | [/fm1/tutorial/](https://wavegraph.org/fm1/tutorial/) |
| WaveGraph DJFM | [/djfm/](https://wavegraph.org/djfm/) | [/djfm/demo/](https://wavegraph.org/djfm/demo/) | [/djfm/tutorial/](https://wavegraph.org/djfm/tutorial/) |

The desktop apps live at [WG-338](https://wavegraph.org/wg338/) and
[WaveGraph DJ](https://wavegraph.org/dj/). The product pages share
`site.css` and `music.css`. Only the demos load the emulator.

## Release links

The [Pages workflow](.github/workflows/pages.yml) runs on pushes to
`gh-pages` and when an app's release workflow requests a rebuild after
verification. Set the Pages publishing source to **GitHub Actions**.
For a manual refresh, run **Deploy wavegraph.org** on `gh-pages`.

Each build reads GitHub Releases and publishes one
[/releases.json](https://wavegraph.org/releases.json) for FM-1, DJFM,
WaveGraph DJ, WG-338, and VIBEFM. Each entry uses the highest stable
version of that package with uploaded downloads and checksums. Drafts,
prereleases, and incomplete releases are skipped. The build fails if
any app has no matching release. To hold one app at a specific version,
add a `"pin": "0.3.0"` field to its entry in [apps.json](.github/apps.json).
Remove the field to follow stable releases again.

Use a field in page text or a quoted HTML attribute.

```html
<a href="{{ djfm.firmware }}">Download DJFM v{{ djfm.version }} (.fwsc)</a>
<a href="{{ djfm.manual }}#supported-tracks">Supported tracks</a>
```

The build substitutes the values before deployment. Unknown fields stop
the build. The finished pages need no JavaScript or GitHub API calls to
show their links. Manual and installation links use the tag's commit.
The desktop pages link to the release with all platform downloads.

### Preview a build

Run the tests from the site root with Node.js 22 or newer. Render a
disposable copy because the build replaces the placeholders in place.
The example uses Bash, jq, and an authenticated GitHub CLI.

```bash
node --test .github/scripts/releases.test.mjs
preview=$(mktemp -d)
git archive HEAD | tar -x -C "$preview"
cd "$preview"
set -o pipefail
gh api --paginate 'repos/wavegraph-audio/wavegraph/releases?per_page=100' |
  jq -s 'add' | node .github/scripts/build-pages.mjs
```

Serve that directory at the HTTP root. DJFM is ready to play.
For the groovebox, also run `.github/scripts/fetch-firmware.sh` there.

## Field guides

[Learn DJFM!](https://wavegraph.org/djfm/tutorial/) covers the USB
player and the two demo tracks. Serve the preview at the
HTTP root. The guide uses the fonts, print layout, and lesson styles in
`fm1/tutorial/guide.css`. It works without a firmware image. Try these
checks before publishing.

- Open the old `/fm1/djfm/#usb` and `/fm1/djfm/tutorial/?tips=ultra#load`
  bookmarks. The redirects should keep the section and selected tips
  at `/djfm/#usb` and `/djfm/tutorial/?tips=ultra#load`. Switch tips
  and follow a lesson link. Reload to check the selected tips and lesson.
- In lesson 3, listen to the four pairs of metronome clicks. Push B six
  times from its initial 60 ms delay. Both rows and both clicks line up.
  Drag once, then try a new gap. Audio starts only on request.
- Check the key map on a phone. Print on A4 and Letter. Each lesson
  starts on a new page and includes both sets of tips. Disable JavaScript
  to check the text, lesson links, and diagrams on their own.

The catalog, DJFM page, and guide share `djfm/decks.svg`. It illustrates
the USB mixer, with example titles, waveforms, and cues. The screenshot
in `djfm/tutorial/standalone.png` comes from the standalone emulator with
both tracks playing. Its white playhead sits higher than the green line
on the USB player.

[Learn WaveGraph!](https://wavegraph.org/fm1/tutorial/) walks through a
909 beat, a 303 bassline, and a two-scene take. The static files under
`fm1/tutorial/` work without the emulator firmware. Serve the preview
over HTTP and open `/fm1/tutorial/` to try the practice bar, or print the
page for the six lessons on paper. Link to a lesson with the comparison
notes selected, for example `/fm1/tutorial/?from=shrub#drums` or
`/fm1/tutorial/?from=jiant#jam`.

The LCD captures and the two stereo excerpts follow FM-1 v0.2.0 in
fm1-emu. The PHRASE and drum STEP screens illustrate newer controls.
The practice bar plays single hits from wavegraph-909. The closed hat is
from [Kevin B.'s CC0 kit](https://github.com/wavegraph-audio/wavegraph/blob/db48f424ea9875424eb03f92c0d35e48b15ec5b1/instruments/wavegraph-909/samples/README.md).
The site serves Latin WOFF2 files for Barlow Condensed, DM Mono, and
Inter locally. See the [font licenses](fm1/tutorial/fonts/LICENSES.txt).

The [TB-303 listening tour](https://wavegraph.org/303/) follows Saw
and Square from the oscillator to the jack. Its page, circuit diagrams,
scope traces, and recordings live with `instruments/wavegraph-303` on
`main`. The Pages build publishes that revision's rustdoc beside the
tour. Changes to the instrument source or tour assets trigger a rebuild.

## Emulators

Open the [FM-1 emulator](https://wavegraph.org/fm1/demo/) and press
**Space** or click **PLAY** for the factory arrangement. In the
[DJFM emulator](https://wavegraph.org/djfm/demo/), press **Space** to
start Silver Box, press **Right** to focus Night Shift, and press
**Space** to start it. Drag K2 and K3 to mix. Both players boot on
page load. Playing the panel also enables sound if the browser initially
blocks it.

The Pages workflow downloads the FM-1 image selected in `releases.json`,
verifies the raw image's attestation, and packages the image and its manifest
with the site. The emulator fetches both from wavegraph.org on startup.
The downloader pins the `fm1-build` v1 tag object for v0.1.1 through v0.1.8
and v0.2.0. New releases require the v2 tag object.
The site includes the signed bundle for v0.1.7, the last image built in
`fm1-rust/wavegraph`. Later releases use the new repository's attestations.

DJFM ships two builds. The hardware links follow the released USB player
(`.fwsc`). The browser uses the standalone v0.3.0 demo with two built-in
tracks and no USB or Bluetooth input. Its raw image in `emulator/djfm/`
comes from the
`wavegraph-djfm-demo` artifact of [release run 52679090710](https://github.com/wavegraph-audio/wavegraph/actions/runs/52679090710)
at `19a40d92720aac0956f14ab8c4019bb9e51c42e5`. Its SHA-256 is
`817e0a49d41b03698929d0b31a008a54cdd730e1d70c2b7759c6e8f450cb3289`.

To refresh the standalone demo, extract `wavegraph-djfm.bin` from the
`wavegraph-djfm-demo` artifact, or run `./wavegraph-djfm/build-demo.sh`
at the tag. Replace the previous image with the new versioned file,
update `emulator/djfm/current.json`, and record the run and digest here.
The site keeps working after the CI artifact expires.

The web core and panel come from [fm1-emu 736aded](https://github.com/joakimeriksson/fm1-emu/tree/736aded65c8e2e9d652cf595fca248734483a877).
The worker places the application at XIP offset `0x120` and boots it at
`0x02000120`. Audio and controls stay in the browser.
