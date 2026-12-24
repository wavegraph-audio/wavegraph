# WaveGraph FM-1

Back up your FM-1 before changing firmware. This package installs 160 factory clips and resets the writable sequencer bank. To carry both 303s, the 808, the 909, and your scenes and take forward, save on the FM-1 and receive into the matching WG-338 before flashing. Keep WG-338 open and send the bank back after installing. [Bank sync and supported instruments](https://github.com/wavegraph-audio/wavegraph/blob/main/wg338/README.md#synchronize-with-an-fm-1)

The standalone `.fwsc` and the [Firmware Hub browser installer](https://thefirmwarehub.com/firmware/wavegraphfm1/) include all four breaks, RAVE RISE, and OH HO. Hub updates from a running WaveGraph require the USB-enabled FM-1 revision (CHIP_ID 0x6f01). An unsuccessful loader handoff restarts the instrument.

The versioned `.bin` is the raw image for the [browser emulator](https://wavegraph.org/fm1/). For controls and sample credits, see the firmware guide in the tagged source.

## Extended sample bank

The extended package adds MIN7 STAB, AIRHORN, LASER ZAP, RAVE STAB, and OOH.

1. **Save a full flash backup.** The optional samples can overwrite stock
   sounds or data left by another firmware. Back up your sequencer edits too.
2. Unzip the release's `-extended.zip`. In [M-Flasher](https://github.com/jvitkauskas/m-flasher/releases)
   0.13.0 or later, choose **Firmware** and select the `-extended.fwsc`.
3. Check that the plan lists `res.bin` for installation or says it is already
   in place. Review the affected sectors before writing.
4. After restarting, select **SAMPLER**. Turn **ALGORITHM** four clicks
   clockwise from **AMEN BRK**. With the full bank, you should see **MIN7 STAB**.

You can use the Hub for subsequent updates. The standard package leaves the
extended bank in place. Only recordings that match the running firmware
appear in the picker. If one disappears after an update, install the matching
extended package to refresh the bank.

## Update loader and boot area

The Felucca loader is MPL-2.0. Its complete source is the [pinned Felucca BSP](https://github.com/hugelton/felucca-bsp/tree/1469240242ff4bd7a5d8b0fe4ea910cb3c894daa) with the [fm1-cli 0.3.0 loader patch](https://github.com/fm1-rust/fm1-rust/blob/0fd47d4b52fc321c1f24f2f5b61f05853111c3d0/fm1-cli/src/package/hub/loader.patch). The release includes LICENSE-MPL and the V15 boot area's NOTICE and LICENSE-APACHE.
