import { test, expect } from "@playwright/test";
import { readFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";

const path = name => fileURLToPath(new URL(`../../fixtures/${name}`, import.meta.url));

async function readInputs(page, names) {
  await page.goto("./");
  await page.evaluate(count => {
    for (let i = 0; i < count; i++) {
      const input = document.createElement("input");
      input.type = "file";
      input.id = `test-input-${i}`;
      input.hidden = true;
      document.body.append(input);
    }
  }, names.length);
  for (const [index, name] of names.entries()) {
    await page.locator(`#test-input-${index}`).setInputFiles(path(name));
  }
}

const modes = [
  { mode: "aes", game: "comet-catch", ext: "neo", marker: "b1050004ca47", peakFloor: 1800,
    frame: "d016cb23dbfa0e337b6b9c7177c6a71aefc773e1503b5e6b6bda6d294070a89f",
    audio: "c1b714b3f521a180e1ea7d309ffd103f5d14b0dc0d8700a51750e783cb886681" },
  { mode: "mvs", game: "signal-light", ext: "zip", marker: "b1050001beac", peakFloor: 1800,
    frame: "0967970e4c3c2fddde45773e911825846626a625a0981b5355790bd48b32536c",
    audio: "a042a08989d26028412f70a2b847818e6f95301e2aa7a6efb8a844a1bedb4c53" },
];

for (const target of modes) {
  test(`${target.mode} uses the native-equivalent Wasm core and restores deterministically`, async ({ page }) => {
    const { mode, game, ext } = target;
    await readInputs(page, [`generated/${mode}-bios.zip`, `generated/${game}.${ext}`, `generated/${game}.${ext === "neo" ? "zip" : "neo"}`]);
    const replay = (await readFile(path(`${game}.replay`), "utf8")).split("\n")
      .filter(row => /^\d/.test(row))
      .map(row => row.split(/\s+/).map((field, index) => Number.parseInt(field, index ? 16 : 10)));
    const result = await page.evaluate(async ({ mode, replay }) => {
      const { default: init, Player } = await import("./neogeo_wasm.js");
      await init();
      const file = async index => new Uint8Array(await document.getElementById(`test-input-${index}`).files[0].arrayBuffer());
      const [bios, main, equivalent] = await Promise.all([file(0), file(1), file(2)]);
      const core = new Player(main, bios, mode);
      const other = new Player(equivalent, bios, mode);
      const hex = bytes => Array.from(bytes, byte => byte.toString(16).padStart(2, "0")).join("");
      const digest = async data => hex(new Uint8Array(await crypto.subtle.digest("SHA-256", data)));
      let state;
      let bits = [0, 0, 0, 0];
      const sound = new Uint8Array(120 * 4096);
      let length = 0;
      let peak = 0;
      for (let i = 0; i < 120; i++) {
        const event = replay.find(row => row[0] === i);
        if (event) bits = event.slice(1);
        core.run_frame(...bits);
        other.run_frame(...bits);
        const samples = core.audio();
        for (const sample of samples) peak = Math.max(peak, Math.abs(sample));
        const data = new Uint8Array(samples.buffer);
        sound.set(data, length);
        length += data.length;
        if (i === 9) state = core.save_state();
      }
      const image = await digest(core.framebuffer().buffer);
      const audio = await digest(sound.subarray(0, length));
      const marker = hex(core.work_prefix()).slice(0, 12);
      const identical = core.cartridge_id() === other.cartridge_id()
        && image === await digest(other.framebuffer().buffer)
        && await digest(core.audio().buffer) === await digest(other.audio().buffer);
      const before = await digest(other.save_state());
      const savedCard = hex(core.card());
      const savedBackup = hex(core.backup());
      core.load_state(state);
      bits = replay.filter(event => event[0] < 10).at(-1).slice(1);
      for (let i = 10; i < 120; i++) {
        const event = replay.find(row => row[0] === i);
        if (event) bits = event.slice(1);
        core.run_frame(...bits);
      }
      const continued = before === await digest(core.save_state());
      const retainsSaves = hex(core.card()) === savedCard && hex(core.backup()) === savedBackup;
      const bad = state.slice();
      bad[bad.length - 50] ^= 1;
      let rejected = false;
      try { core.load_state(bad); } catch { rejected = true; }
      const atomic = before === await digest(core.save_state());
      core.free();
      other.free();
      return { image, audio, marker, peak, identical, continued, retainsSaves, rejected, atomic };
    }, { mode, replay });
    expect(result).toMatchObject({
      image: target.frame, audio: target.audio, marker: target.marker,
      identical: true, continued: true, retainsSaves: true, rejected: true, atomic: true,
    });
    expect(result.peak).toBeGreaterThan(target.peakFloor);
  });
}

const longEvidence = {
  aes: {
    frame: "90f39a99a52954a17ea38c4e5c086fa0589b43c77b4a1e2ed9e2ba2bf785c2e2",
    audio: "8806b0263b8c69e4afc6dee2601dec750bd8a5bc80ebb4466853dc6030e92ffe",
    marker: "b1050007ca47", samples: 14577307,
  },
  mvs: {
    frame: "0967970e4c3c2fddde45773e911825846626a625a0981b5355790bd48b32536c",
    audio: "c943c92a04d56cb4483c4bf01780423e42213c8516fb51b0b0724cd011d46098",
    marker: "b1050001beac", samples: 14679244,
  },
};

for (const { mode, game, ext } of modes) {
  test(`${mode} completes five emulated minutes of replay with repeated scoring`, async ({ page }) => {
    await readInputs(page, [`generated/${mode}-bios.zip`, `generated/${game}.${ext}`]);
    const replay = (await readFile(path(`generated/${game}.replay`), "utf8")).split("\n")
      .filter(row => /^\d/.test(row))
      .map(row => row.split(/\s+/).map((field, index) => Number.parseInt(field, index ? 16 : 10)));
    const result = await page.evaluate(async ({ mode, replay }) => {
      const { default: init, Player } = await import("./neogeo_wasm.js");
      await init();
      const local = async index => new Uint8Array(await document.getElementById(`test-input-${index}`).files[0].arrayBuffer());
      const player = new Player(await local(1), await local(0), mode);
      const hex = bytes => Array.from(bytes, byte => byte.toString(16).padStart(2, "0")).join("");
      const digest = async data => hex(new Uint8Array(await crypto.subtle.digest("SHA-256", data)));
      const frames = 18100;
      const pcm = new Int16Array(frames * 1632);
      const events = new Map(replay.map(([frame, ...buttons]) => [frame, buttons]));
      let bits = [0, 0, 0, 0];
      let offset = 0;
      let maximum = 0;
      for (let i = 0; i < frames; i++) {
        bits = events.get(i) ?? bits;
        player.run_frame(...bits);
        const stereo = player.audio();
        pcm.set(stereo, offset);
        offset += stereo.length;
        maximum = Math.max(maximum, player.work_prefix()[3]);
      }
      const data = {
        frame: await digest(player.framebuffer().buffer), audio: await digest(pcm.subarray(0, offset)),
        marker: hex(player.work_prefix()).slice(0, 12), samples: offset / 2, maximum,
      };
      player.free();
      return data;
    }, { mode, replay });
    expect(result).toEqual({ ...longEvidence[mode], maximum: 9 });
  });
}

test("AES BIOS with ORI.B at the reset entry boots the cartridge", async ({ page }) => {
  await readInputs(page, ["generated/aes-ori-bios.zip", "generated/comet-catch.neo"]);
  const marker = await page.evaluate(async () => {
    const { default: init, Player } = await import("./neogeo_wasm.js");
    await init();
    const file = async index => new Uint8Array(await document.getElementById(`test-input-${index}`).files[0].arrayBuffer());
    const player = new Player(await file(1), await file(0), "aes");
    player.run_frame(0, 0, 0, 0);
    const marker = Array.from(player.work_prefix().slice(0, 6));
    player.free();
    return marker;
  });
  expect(marker).toEqual([0xb1, 0x05, 0x00, 0x00, 0xca, 0x47]);
});

test("5 MiB programs expose all four banks in both formats", async ({ page }) => {
  await readInputs(page, ["generated/aes-bios.zip", "generated/program-banks.neo", "generated/program-banks.zip"]);
  const [neo, zip] = await page.evaluate(async () => {
    const { default: init, Player } = await import("./neogeo_wasm.js");
    await init();
    const file = async index => new Uint8Array(await document.getElementById(`test-input-${index}`).files[0].arrayBuffer());
    const bios = await file(0);
    const results = [];
    for (const index of [1, 2]) {
      const player = new Player(await file(index), bios, "aes");
      player.run_frame(0, 0, 0, 0);
      const marker = Array.from(player.work_prefix(), byte => byte.toString(16).padStart(2, "0")).join("");
      results.push({ marker, identity: player.cartridge_id() });
      player.load_state(player.save_state());
      player.free();
    }
    return results;
  });
  expect(neo.marker).toBe("b105f1ed111122223333444411114ead");
  expect(zip).toEqual(neo);
});

test("guest diagnostics program both CPUs, sprite shrink, raster IRQ and stereo sound", async ({ page }) => {
  await readInputs(page, ["generated/aes-bios.zip", "generated/diagnostics.neo", "generated/comet-catch.neo"]);
  const evidence = await page.evaluate(async () => {
    const { default: init, Player } = await import("./neogeo_wasm.js");
    await init();
    const local = async index => new Uint8Array(await document.getElementById(`test-input-${index}`).files[0].arrayBuffer());
    const player = new Player(await local(1), await local(0), "aes");
    const rightPeaks = [];
    let crossings = 0;
    let prior = 0;
    for (let i = 0; i < 5; i++) {
      player.run_frame(0, 0, 0, 0);
      const audio = player.audio();
      let peak = 0;
      for (let j = 0; j < audio.length; j += 2) {
        if (prior <= 0 && audio[j] > 0) crossings++;
        prior = audio[j];
        peak = Math.max(peak, Math.abs(audio[j + 1]));
      }
      rightPeaks.push(peak);
    }
    const rgba = new Uint8Array(player.framebuffer().buffer);
    const pixelAt = (x, y) => Array.from(rgba.subarray(4 * (y * 320 + x), 4 * (y * 320 + x + 1)));
    const pixels = [[0, 0], [32, 16], [33, 16], [32, 17], [32, 18]].map(([x, y]) => pixelAt(x, y));
    const marker = Array.from(player.work_prefix());
    const different = new Player(await local(2), await local(0), "aes");
    let wrongCartRejected = false;
    try { different.load_state(player.save_state()); } catch { wrongCartRejected = true; }
    different.free();
    player.free();
    return { pixels, marker, crossings, rightPeaks, wrongCartRejected };
  });
  expect(evidence.wrongCartRejected).toBe(true);
  const background = [0, 16, 247, 255];
  expect(evidence.pixels).toEqual([background, [255, 0, 0, 255], background, [0, 255, 0, 255], background]);
  expect(evidence.marker).toEqual([0xb1, 5, 0, 0, 0xd1, 0xa6, 0x13, 0x57, 0xab, 0xcd, 0, 5, 0x80, 0, 0, 0]);
  expect(evidence.rightPeaks).toEqual([8160, 0, 0, 0, 0]);
  expect(evidence.crossings).toBeGreaterThan(34);
  expect(evidence.crossings).toBeLessThan(40);
});
