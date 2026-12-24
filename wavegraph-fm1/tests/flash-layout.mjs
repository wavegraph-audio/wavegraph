// Exercise the actual installer against a simulated FM-1 with pre-existing flash data.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { readFileSync, readdirSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { pathToFileURL } from "node:url";

const [flasher, image, mode = "packed", samplerMode = mode, voicing =
    mode === "packed" && samplerMode === "packed" ? "lofi" : "original"] = process.argv.slice(2);
assert.ok(["raw", "packed"].includes(mode), "expected raw or packed cymbals");
assert.ok(["raw", "packed"].includes(samplerMode), "expected raw or packed sampler");
assert.ok(["original", "lofi"].includes(voicing), "expected original or lofi sampler voicing");
const lib = pathToFileURL(resolve(flasher, "web/lib") + "/");
const { appTable, appRead, appFilesStatus, AppStatus, BOOT_AREA, FLASH_SIZE, SECTOR, parsePackage } =
    await import(new URL("formats.js", lib));
const { CHIP_KEY, FM1, planFirmware } = await import(new URL("unit.js", lib));
const previous = new Uint8Array(FLASH_SIZE).fill(0x5a);
const session = { flash: previous, key: CHIP_KEY, analysis: { board: FM1, firmwareModels: [] } };
const update = readFileSync(image + ".fwsc");
const standard = parsePackage(update);
assert.deepEqual(standard.resources, []);
const { target } = planFirmware(session, update);
const raw = readFileSync(image + ".bin");
const files = appTable(target, CHIP_KEY).filter(e => e.attr === 0x82);
assert.deepEqual(files.map(e => e.name), ["app.bin", "assets.bin"]);
const [app, assets] = files;
assert.equal(app.addr, 0x120);
const appEnd = BOOT_AREA + app.addr + app.len;
const assetStart = BOOT_AREA + assets.addr;
const assetEnd = assetStart + assets.len;
assert.equal(assetStart, Math.ceil(appEnd / SECTOR) * SECTOR);
const end = Math.ceil(assetEnd / SECTOR) * SECTOR;
assert.ok(end <= 0xe0000);
const rawStart = BOOT_AREA + app.addr;
assert.ok(raw.subarray(0xdc000 - rawStart).every(b => b === 0xff));
assert.ok(target.subarray(appEnd, assetStart).every(b => b === 0xff));
assert.ok(target.subarray(assetEnd, end).every(b => b === 0xff));
assert.deepEqual(target.subarray(0, BOOT_AREA), previous.subarray(0, BOOT_AREA));
const bankStart = Buffer.from(target).indexOf(Buffer.from("F1S2WGSE"), end);
assert.ok(bankStart >= end && bankStart % SECTOR === 0, "sector-aligned explicit-save bank");
const copy = target[bankStart + 10] * SECTOR;
assert.equal(bankStart + 2 * copy, 0xdc000);
assert.ok(target.subarray(end, bankStart).every(b => b === 0xff));
// The app may advance assets.bin by whole sectors. Both files draw
// on the same free sectors, so their individual maxima are alternatives.
const free = bankStart - end;
console.log(`app ${app.len} B, assets ${assets.len} B, ${free / SECTOR} free sectors before SEQ`);
console.log(`room for app +${assetStart - appEnd + free} B or assets +${bankStart - assetEnd} B`);
const seed = Buffer.from(target.subarray(bankStart, bankStart + copy));
const length = seed.readUInt32LE(copy - 248);
assert.equal(copy, 3 * SECTOR);
assert.equal(length, 8, "factory edit bank holds only its header and fingerprint");
assert.equal(seed.toString("ascii", 256, 260), "WGE1");
assert.equal(seed.toString("ascii", copy - 256, copy - 252), "DONE");
assert.ok(target.subarray(bankStart + copy, 0xdc000).every(b => b === 0xff));
assert.deepEqual(target.subarray(0xdc000), previous.subarray(0xdc000));
const edited = target.slice();
edited.fill(0x44, bankStart, bankStart + 2 * copy);
const reset = planFirmware({ ...session, flash: edited }, update);
assert.deepEqual(reset.target, target);
assert.ok(reset.sectors.every(s => s >= bankStart && s < 0xdc000));
assert.equal(appFilesStatus(target, CHIP_KEY), AppStatus.OK);
assert.deepEqual(planFirmware({ ...session, flash: target }, update).sectors, []);
for (const file of files) {
    const installed = appRead(target, BOOT_AREA, file.addr, file.len, CHIP_KEY);
    const offset = file.addr - app.addr;
    assert.deepEqual(Buffer.from(installed), raw.subarray(offset, offset + file.len));
    const damaged = target.slice();
    damaged[BOOT_AREA + file.addr] ^= 1;
    assert.equal(appFilesStatus(damaged, CHIP_KEY), AppStatus.BAD_CRC);
}

// Both emulator images span the gap after SEQ. Only the extended package
// supplies bytes for the optional samples, in a separate sector-aligned file.
const highStart = 0xed000;
const extendedRaw = readFileSync(image + "-extended.bin");
const high = extendedRaw.subarray(highStart - rawStart);
assert.equal(extendedRaw.length, raw.length);
assert.deepEqual(extendedRaw.subarray(0, highStart - rawStart), raw.subarray(0, highStart - rawStart));
const extended = readFileSync(image + "-extended.fwsc");
const pkg = parsePackage(extended);
assert.equal(pkg.identity, standard.identity);
assert.equal(pkg.resources.length, 1);
const [resource] = pkg.resources;
assert.equal(resource.name, "res.bin");
assert.equal(resource.addr, highStart);
assert.equal(resource.data.length, Math.ceil(high.length / SECTOR) * SECTOR);
assert.ok(high.length > 0 && highStart + resource.data.length <= 0xfc000);
assert.ok(resource.data.subarray(high.length).every(b => b === 0xff));

// The packages use different directories (Hub VM vs. M-Flasher USR).
// Code, factory data, and saved-edit seeds must still match byte for byte.
// Compare all the way through the unused gap and the factory sectors.
const { target: installed } = planFirmware(session, extended);
const expected = target.slice();
expected.set(resource.data, highStart);
assert.equal(appFilesStatus(installed, CHIP_KEY), AppStatus.OK);
assert.deepEqual(installed.subarray(0, BOOT_AREA), previous.subarray(0, BOOT_AREA));
assert.deepEqual(installed.subarray(rawStart), expected.subarray(rawStart));
assert.deepEqual(Buffer.from(appRead(installed, BOOT_AREA, highStart - BOOT_AREA, high.length, CHIP_KEY)), high);
const withSamples = { ...session, flash: installed };
assert.deepEqual(planFirmware(withSamples, extended).sectors, []);
assert.deepEqual(planFirmware(withSamples, update).target, expected, "standard update preserves installed samples");
// A stale bank can be repaired without rewriting the application.
const stale = installed.slice();
stale[highStart] ^= 1;
const repair = planFirmware({ ...session, flash: stale }, extended);
assert.deepEqual(repair.sectors, [highStart]);
assert.deepEqual(repair.target, installed);
console.log(`res.bin ${high.length} B, ${resource.data.length / SECTOR} sectors`);

// Catch accidental copies left in code, including references to a library's stock banks.
const code = raw.subarray(0, app.len);
const upper = raw.subarray(assets.addr - app.addr, assets.addr + assets.len - app.addr);
const patternNotice = readFileSync(new URL("../../wavegraph-patterns/midi/NOTICE.txt", import.meta.url));
assert.ok(upper.includes(patternNotice));
assert.deepEqual(raw.subarray(bankStart - rawStart, 0xdc000 - rawStart), Buffer.from(target.subarray(bankStart, 0xdc000)));
function checkAsset(name, bytes, bank = upper) {
    const file = bank === high ? "res.bin" : "assets.bin";
    const other = bank === high ? upper : high;
    const at = bank.indexOf(bytes);
    assert.ok(at >= 0, `${name} missing from ${file}`);
    assert.equal(bank.indexOf(bytes, at + 1), -1, `${name} repeated in ${file}`);
    assert.ok(!other.includes(bytes), `${name} appears in both banks`);
    assert.ok(!code.includes(bytes), `${name} duplicated in app.bin`);
}

function checkAbsent(name, bytes) {
    assert.ok(!upper.includes(bytes) && !high.includes(bytes) && !code.includes(bytes), `${name} unexpectedly included`);
}

// WTD1 stores one directory entry per frame and harmonic limit. Recover
// the original WT12 pairs directly from the installed words, independently
// of the firmware's phase interpolator and the host's choice of anchors.
function unpackWavetable(start) {
    const points = [256, 128, 64, 32, 32, 32];
    const frames = upper.readUInt32LE(start + 4);
    assert.ok(frames === 2 || frames === 64, "unexpected WTD1 frame count");
    const samples = points.reduce((sum, n) => sum + n, 0);
    const pcm = Buffer.alloc(frames * samples * 3 / 2);
    const firstCycle = start + 8 + frames * points.length * 4;
    let end = firstCycle, entry = start + 8, dest = 0;
    function sample(base, width, index) {
        const bit = index * width;
        const word = upper.readUInt32LE(base + (bit >> 3)) >>> (bit & 7);
        return (word << (32 - width)) >> (32 - width);
    }
    for (let frame = 0; frame < frames; frame++) {
        for (const [level, count] of points.entries()) {
            const row = upper.readUInt32LE(entry);
            entry += 4;
            const anchor = start + 4 * (row >>> 18);
            const delta = start + 4 * ((row >>> 4) & 0x3fff);
            const width = row & 15;
            assert.ok(anchor >= firstCycle && width < 12, "invalid WTD1 anchor or width");
            assert.ok(width ? delta >= firstCycle : delta === start, "invalid WTD1 difference");
            // The fundamental is antisymmetric. Only its first half is stored.
            const stored = level === points.length - 1 ? count / 2 : count;
            end = Math.max(end, anchor + 4 * Math.ceil(stored * 12 / 32),
                delta + 4 * Math.ceil(stored * width / 32));
            let even = 0;
            for (let i = 0; i < count; i++) {
                const index = i % stored;
                let value = sample(anchor, 12, index);
                if (width) value += sample(delta, width, index);
                if (i >= stored) value = -value;
                assert.ok(value >= -2048 && value <= 2047, "WTD1 sample out of range");
                if (i % 2 === 0) {
                    even = value & 0xfff;
                } else {
                    dest = pcm.writeUIntLE(even | ((value & 0xfff) << 12), dest, 3);
                }
            }
        }
    }
    assert.equal(upper.readUInt32LE(end), 0, "WTD1 lookahead word");
    checkAsset("WTD1", upper.subarray(start, end + 4));
    checkAbsent("uncompressed WT12", pcm);
    return pcm;
}

// The two organ sources are generated by wavegraph-wavetable/build.rs.
// Pin their decoded WT12 digests so the installer test needs no build tree.
const organs = new Map([
    ["d15cf1ee10e53556d48ff7d8909237d17a3a27251c94f05d62fcdcc84ae1fe3a", "house"],
    ["01030970fdaf8a54647b477ef2f1576ca705dfa5cf910274a857656218dec3e7", "analog"],
]);
const waveEdit = [];
for (let at = upper.indexOf("WTD1"); at >= 0; at = upper.indexOf("WTD1", at + 4)) {
    const pcm = unpackWavetable(at);
    if (upper.readUInt32LE(at + 4) === 2) {
        const digest = createHash("sha256").update(pcm).digest("hex");
        assert.ok(organs.delete(digest), "unexpected or repeated organ bank");
    } else {
        waveEdit.push(pcm);
    }
}
assert.equal(organs.size, 0, `missing organ banks: ${[...organs.values()]}`);
assert.equal(waveEdit.length, 2, "expected two WaveEdit banks");

function pcm1Header(frames) {
    const header = Buffer.alloc(8);
    header.write("PCM1");
    header.writeUInt32LE(frames, 4);
    return header;
}

function cymbalHeader(frames) {
    const header = Buffer.alloc(8);
    header.write("WGR1");
    header.writeUInt32LE(frames, 4);
    return header;
}

// Decode the installed WGR1 cymbal one bit at a time, independently
// of the firmware's 32-bit lookahead. Include the final short group.
function checkCymbal(pcm, name) {
    const frames = pcm.length / 2;
    const header = cymbalHeader(frames);
    const start = upper.indexOf(header);
    assert.ok(start >= 0, name);
    assert.equal(upper.indexOf(header, start + 1), -1, name);
    checkAbsent(name, pcm);
    checkAbsent(name + " PCM1", pcm1Header(frames));
    let bit = 8 * (start + header.length);
    function read(count) {
        let value = 0;
        for (let i = 0; i < count; i++, bit++) {
            value = (value << 1) | ((upper.readUInt8(bit >> 3) >> (7 - (bit & 7))) & 1);
        }
        return value;
    }
    let a = 0, b = 0, c = 0, k = 0;
    for (let i = 0; i < frames; i++) {
        if (i % 128 === 0) k = read(4);
        let q = 0;
        while (read(1) === 0) {
            q++;
            assert.ok(q + 1 + k <= 24, name);
        }
        const folded = (q << k) | read(k);
        assert.ok(folded <= 65535, name);
        const error = (folded >> 1) ^ -(folded & 1);
        const predicted = (6 * a - 5 * b + 2 * c) >> 2;
        [a, b, c] = [(predicted + error) << 16 >> 16, a, b];
        assert.equal(a, pcm.readInt16LE(2 * i), name);
    }
    // Remaining bits in the last byte and all three guard bytes are zero.
    assert.equal(read((8 - (bit & 7)) & 7), 0, name);
    assert.equal(read(24), 0, name);
    checkAsset(name, upper.subarray(start, bit >> 3));
}

// Find the PCM1 clip by its frame count, then check the installed bit stream
// against the source PCM, including the final, possibly short group.
function checkPackedClip(pcm, name, predictive, bank) {
    const frames = pcm.length / 2;
    const header = pcm1Header(frames);
    const start = bank.indexOf(header);
    assert.ok(start >= 0, name);
    assert.equal(bank.indexOf(header, start + 1), -1, name);
    checkAbsent(name + " raw PCM", pcm);
    let offset = start + header.length;
    let sample = 0, delta = 0;
    for (let first = 0; first < frames; first += 32) {
        const width = bank.readUInt8(offset++);
        assert.ok(width >= 1 && width <= 16, name);
        const count = Math.min(32, frames - first);
        for (let i = 0; i < count; i++) {
            let value = 0;
            for (let b = 0; b < width; b++) {
                const bit = i * width + b;
                value |= ((bank.readUInt8(offset + (bit >> 3)) >> (bit & 7)) & 1) << b;
            }
            const sign = 1 << (width - 1);
            let decoded = (value ^ sign) - sign;
            if (predictive) {
                if ((first + i) % 128 === 0) sample = delta = 0;
                delta = (delta + decoded) << 16 >> 16;
                sample = (sample + delta) << 16 >> 16;
                decoded = sample;
            }
            assert.equal(decoded, pcm.readInt16LE(2 * (first + i)), name);
        }
        offset += Math.ceil(count * width / 8);
    }
    checkAsset(name, bank.subarray(start, offset), bank);
}

for (const [path, extension] of [
    ["../../instruments/wavegraph-909/samples/", ".s16le"],
    ["../../instruments/wavegraph-wavetable/banks/", ".wt12"],
    ["../samples/rave/", ".s16le"],
    ["../samples/rave/", ".ima"],
    ["../samples/rave/", ".txt"],
    ["../assets/", ".2bpp"],
    ["../assets/panel-type/", ".raw"],
    ["../../wavegraph-ui/assets/panel-type/", ".raw"],
    ["../../wavegraph-ui/assets/panel-type/", ".txt"],
    ["../../wavegraph-patterns/midi/", ".txt"],
]) {
    const dir = new URL(path, import.meta.url);
    const names = readdirSync(dir).filter(name => name.endsWith(extension));
    assert.ok(names.length, path);
    for (const name of names) {
        const bytes = readFileSync(new URL(name, dir));
        const rave = path === "../samples/rave/";
        const hitMaster = rave && ["house-m7.s16le", "zap.s16le", "stab.s16le"].includes(name);
        // The full-rate hits and the raw horn together would exceed 60 KiB.
        const optional = name === "horn.s16le" || name === "diva-ooh.ima"
            || (name.endsWith("-lofi.ima") && samplerMode === "packed");
        const bank = optional ? high : upper;
        const packing = rave ? samplerMode : mode;
        const fullBreak = voicing === "original" && mode === "packed" && samplerMode === "packed";
        const breakName = fullBreak ? "amen.ima" : "amen-compact.ima";
        if (extension === ".wt12") {
            assert.equal(waveEdit.filter(bank => bank.equals(bytes)).length, 1, name);
        } else if (hitMaster && voicing === "lofi") {
            checkAbsent(name, bytes);
            checkAbsent(name + " PCM1", pcm1Header(bytes.length / 2));
        } else if (name.endsWith("-lofi.ima") && voicing === "original") {
            checkAbsent(name, bytes);
        } else if (name.startsWith("amen") && extension === ".ima" && name !== breakName) {
            checkAbsent(name, bytes);
        } else if (!rave && name === "closed-hat.s16le") {
            checkAsset(name, bytes);
            checkAbsent(name + " WGR1", cymbalHeader(bytes.length / 2));
        } else if (!rave && extension === ".s16le" && packing === "packed") {
            checkCymbal(bytes, name);
        } else if (extension === ".s16le" && (packing === "packed" || (mode === "raw" && hitMaster))) {
            checkPackedClip(bytes, name, rave, bank);
        } else {
            checkAsset(name, bytes, bank);
        }
    }
}

// Check the packaged atlases against the locked font sources. The 9×15 face
// supplies pixels for two labels at build time.
// The same embedded-graphics crate supplies the host and firmware fonts.
// Avoid unpacking desktop dependencies for every other OS to locate it.
const host = execFileSync("rustc", ["--print", "host-tuple"], { encoding: "utf8" }).trim();
const metadata = JSON.parse(execFileSync("cargo", ["metadata", "--locked", "--format-version=1", "--filter-platform", host], {
    cwd: new URL("../", import.meta.url),
    encoding: "utf8",
    maxBuffer: 16 * 1024 * 1024,
}));
const graphics = metadata.packages.filter(pkg => pkg.name === "embedded-graphics");
assert.equal(graphics.length, 1, "expected one locked embedded-graphics version");
const ascii = resolve(dirname(graphics[0].manifest_path), "fonts/raw/ascii");
for (const name of ["font_6x10.raw", "font_7x13_bold.raw"]) {
    checkAsset(name, readFileSync(resolve(ascii, name)));
}
checkAbsent("font_9x15_bold.raw", readFileSync(resolve(ascii, "font_9x15_bold.raw")));
