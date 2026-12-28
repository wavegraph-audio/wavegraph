# wavegraph.org

Start at [wavegraph.org](https://wavegraph.org/) to follow a track from
[WG-338](https://wavegraph.org/wg338/) to [WaveGraph DJ](https://wavegraph.org/dj/) or [DJFM](https://wavegraph.org/fm1/djfm/).
The product pages use site.css and music.css. The rack and deck diagrams
illustrate the controls and timing. They are not screenshots.

[Learn DJFM!](https://wavegraph.org/fm1/djfm/tutorial/) covers the USB
browser firmware and the two demo tracks. Serve the checkout at the
HTTP root. The guide uses the fonts, print layout, and lesson styles in
`fm1/tutorial/guide.css`. It works without a firmware image. Try these
checks before publishing.

- Open `/fm1/djfm/tutorial/?tips=ultra#load`. Switch tips and follow a
  lesson link. Reload to check the selected tips and lesson.
- In lesson 3, listen to the four pairs of metronome clicks. Push B six
  times from its initial 60 ms delay. Both rows and both clicks line up.
  Drag once, then try a new gap. Audio starts only on request.
- Check the key map on a phone. Print on A4 and Letter. Each lesson
  starts on a new page and includes both sets of tips. Disable JavaScript
  to check the text, lesson links, and diagrams on their own.

Open the [FM-1 emulator](https://wavegraph.org/fm1/). It boots on page load.
Press **Space** or click **PLAY** for the factory arrangement. Playing the
panel also enables sound if the browser initially blocks it.

[Learn WaveGraph!](https://wavegraph.org/fm1/tutorial/) walks through a
909 beat, a 303 bassline, and a two-scene take. The static files under
`fm1/tutorial/` work without the emulator firmware. Serve this checkout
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

The [Pages workflow](.github/workflows/pages.yml) publishes on pushes to
`gh-pages` and after the [firmware release workflow](https://github.com/wavegraph-audio/wavegraph/blob/main/.github/workflows/release-fm1.yml)
verifies a release. It downloads the highest stable FM-1 release from GitHub,
verifies the raw image's attestation, and packages the image and its manifest
with the site. The emulator fetches both from wavegraph.org on startup.
The downloader pins the `fm1-build` v1 tag object for v0.1.1 through v0.1.8
and v0.2.0. New releases require the v2 tag object.
The site includes the signed bundle for v0.1.7, the last image built in
`fm1-rust/wavegraph`. Later releases use the new repository's attestations.
Set the repository's Pages publishing source to **GitHub Actions** to enable
artifact deployments.

For a local preview, run `.github/scripts/fetch-firmware.sh` from the repository
root with an authenticated GitHub CLI, Bash, jq and GNU sort. Then serve the
checkout with a static HTTP server and open `/fm1/`.

The web core and panel come from [fm1-emu 736aded](https://github.com/joakimeriksson/fm1-emu/tree/736aded65c8e2e9d652cf595fca248734483a877).
The worker places the application at XIP offset `0x120` and boots it at
`0x02000120`. Audio and controls stay in the browser.
