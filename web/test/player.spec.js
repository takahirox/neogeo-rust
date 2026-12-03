import { test, expect, devices } from "@playwright/test";
import { readFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";

const file = name => fileURLToPath(new URL(`../../fixtures/generated/${name}`, import.meta.url));
const artifact = name => fileURLToPath(new URL(`../../target/evidence/${name}`, import.meta.url));

async function select(page, mode, name) {
  await page.locator("#mode").selectOption(mode);
  await expect(page.locator("#select-coin")).toHaveText(mode === "mvs" ? "Coin" : "Select");
  await page.locator("#bios-file").setInputFiles(file(`${mode}-bios.zip`));
  await expect(page.locator("#bios-name")).toHaveText(`${mode}-bios.zip`);
  await page.locator("#game-file").setInputFiles(file(name));
  await expect(page.locator("#game-name")).toHaveText(name);
  await expect(page.locator("#play")).toHaveText("Pause");
}

async function frame(page) {
  return Number(await page.locator("canvas").getAttribute("data-frame") ?? 0);
}

async function waitFrame(page, want) {
  await expect.poll(() => frame(page)).toBeGreaterThanOrEqual(want);
}

async function tap(page, key) {
  await page.keyboard.down(key);
  const start = await frame(page);
  await waitFrame(page, start + 4);
  await page.keyboard.up(key);
}

test("subpath boot, local picker, controls, state and ROM-free network", async ({ page }) => {
  const requests = [];
  const failures = [];
  page.on("request", request => requests.push(new URL(request.url()).pathname));
  page.on("pageerror", error => failures.push(error.message));
  page.on("console", entry => { if (entry.type() === "error") failures.push(entry.text()); });
  await page.goto("./");
  await expect(page.locator("#status")).toBeEmpty();
  await expect(page.locator("#empty")).toBeVisible();
  await page.screenshot({ path: artifact("desktop-empty.png") });
  await page.locator("#help summary").click();
  await expect(page.getByRole("heading", { name: "Keyboard" })).toBeVisible();
  await page.screenshot({ path: artifact("desktop-help.png") });
  await page.locator("#help summary").click();
  await page.locator("#pick-game").click();
  await expect(page.locator("#games-dialog")).toBeVisible();
  await page.screenshot({ path: artifact("desktop-picker.png") });
  const chooserPromise = page.waitForEvent("filechooser");
  await page.locator("#open-game").click();
  const chooser = await chooserPromise;
  await chooser.setFiles([]);
  await expect(page.locator("#empty")).toBeVisible();

  await select(page, "aes", "comet-catch.neo");
  await waitFrame(page, 4);
  const before = await page.locator("canvas").evaluate(c => c.toDataURL());
  await tap(page, "Enter");
  await tap(page, "z");
  await expect.poll(() => page.locator("canvas").evaluate(c => c.toDataURL())).not.toBe(before);
  await page.screenshot({ path: artifact("aes-loaded.png") });

  await page.locator("#game-file").setInputFiles({ name: "broken.neo", mimeType: "application/octet-stream", buffer: Buffer.from("NEO\x01") });
  await expect(page.locator("#status")).toContainText("invalid .neo");
  await expect(page.locator("#game-name")).toHaveText("comet-catch.neo");
  await page.locator("#bios-file").setInputFiles(file("mvs-bios.zip"));
  await expect(page.locator("#status")).toContainText("aes-bios.bin");
  await expect(page.locator("#bios-name")).toHaveText("aes-bios.zip");

  await page.locator("#play").click();
  const paused = await frame(page);
  await page.waitForTimeout(100);
  expect(await frame(page)).toBe(paused);
  await page.locator("#display").selectOption("pixel");
  await page.locator("#scale").selectOption("1");
  await expect(page.locator(".screen")).toHaveAttribute("data-display", "pixel");
  await expect(page.locator(".screen")).toHaveAttribute("data-scale", "1");
  await page.locator("#mute").click();
  await expect(page.locator("#mute")).toHaveAttribute("aria-pressed", "true");

  await page.locator("#states").click();
  await page.locator("#capture").click();
  await expect(page.locator("#state-list li")).toHaveCount(1);
  await page.locator("#state-dialog [data-close]").click();
  await page.locator("#reset").click();
  await waitFrame(page, 3);
  await page.locator("#play").click();
  await page.locator("#states").click();
  await page.locator("#state-list").getByRole("button", { name: "Load", exact: true }).click();
  await expect(page.locator("#state-dialog")).not.toBeVisible();
  expect(await frame(page)).toBe(paused);
  await page.locator("#fullscreen").click();
  await expect.poll(() => page.evaluate(() => document.fullscreenElement?.id)).toBe("presentation");
  await page.screenshot({ path: artifact("aes-fullscreen.png") });
  await page.locator("#fullscreen").click();

  await page.reload();
  await expect(page.locator("#empty")).toBeVisible();
  await expect(page.locator("#bios-name")).toHaveText("aes-bios.zip");
  await expect(page.locator(".screen")).toHaveAttribute("data-display", "pixel");
  await page.locator("#pick-game").click();
  await page.getByRole("button", { name: "comet-catch.neo", exact: true }).click();
  await expect(page.locator("#game-name")).toHaveText("comet-catch.neo");
  await page.locator("#save-data").click();
  const downloadPromise = page.waitForEvent("download");
  await page.locator("#export-save").click();
  const download = await downloadPromise;
  const data = await readFile(await download.path());
  expect(data.subarray(0, 8).toString("hex")).toBe("4e47534156453101");
  expect(data[40]).toBe(1);
  expect(failures).toEqual([]);
  expect(new Set(requests)).toEqual(new Set([
    "/neogeo-rust/", "/neogeo-rust/style.css", "/neogeo-rust/main.js", "/neogeo-rust/audio.js",
    "/neogeo-rust/controls.js", "/neogeo-rust/storage.js", "/neogeo-rust/neogeo_wasm.js",
    "/neogeo-rust/neogeo_wasm_bg.wasm",
  ]));
});

test("erased AES BIOS import preserves the paused game and its memory card", async ({ page }) => {
  await page.goto("./");
  await select(page, "aes", "comet-catch.neo");
  await waitFrame(page, 4);
  await tap(page, "Enter");
  await tap(page, "z");
  await page.locator("#play").click();
  const paused = await frame(page);
  const screenshot = () => page.locator("canvas").evaluate(canvas => canvas.toDataURL());
  const before = await screenshot();

  async function exportCard() {
    await page.locator("#save-data").click();
    const pending = page.waitForEvent("download");
    await page.locator("#export-save").click();
    const data = await readFile(await (await pending).path());
    await page.locator("#save-dialog [data-close]").click();
    return data;
  }

  const card = await exportCard();
  expect(card[40]).toBe(1);
  await page.locator("#bios-file").setInputFiles(file("aes-erased-bios.zip"));
  await expect(page.locator("#status[data-error]")).toHaveText("BIOS program ROM is erased");
  await expect(page.locator("#bios-name")).toHaveText("aes-bios.zip");
  await expect(page.locator("#game-name")).toHaveText("comet-catch.neo");
  await expect(page.locator("#play")).toHaveText("Play");
  expect(await frame(page)).toBe(paused);
  expect(await screenshot()).toBe(before);
  expect(await exportCard()).toEqual(card);

  await page.locator("#play").click();
  await waitFrame(page, paused + 4);
  await page.reload();
  await expect(page.locator("#bios-name")).toHaveText("aes-bios.zip");
  await page.locator("#pick-game").click();
  await page.getByRole("button", { name: "comet-catch.neo", exact: true }).click();
  await expect(page.locator("#game-name")).toHaveText("comet-catch.neo");
  expect(await exportCard()).toEqual(card);
});

for (const extension of ["neo", "zip"]) {
  test(`oversized ${extension} import preserves the active game and its saves`, async ({ page }) => {
    await page.goto("./");
    await select(page, "mvs", "signal-light.zip");
    await waitFrame(page, 5);
    await tap(page, "1");
    await tap(page, "Enter");
    await expect.poll(async () => {
      await tap(page, "z");
      await waitFrame(page, await frame(page) + 4);
      return page.evaluate(async () => (await (await import("./storage.js")).get("card"))?.[1] ?? 0);
    }).toBeGreaterThan(0);

    async function exportSaves() {
      await page.locator("#save-data").click();
      const data = [];
      for (const device of ["card", "backup"]) {
        await page.locator("#save-kind").selectOption(device);
        const pending = page.waitForEvent("download");
        await page.locator("#export-save").click();
        data.push(await readFile(await (await pending).path()));
      }
      await page.locator("#save-dialog [data-close]").click();
      return data;
    }

    const [card, backup] = await exportSaves();
    expect(card[41]).toBeGreaterThan(0);
    expect(backup.readUInt16BE(40)).toBe(card[41]);
    const before = await frame(page);

    await page.locator("#game-file").setInputFiles(file(`oversized-program.${extension}`));
    await expect(page.locator("#status")).toHaveText("P ROM exceeds the 5 MiB program map");
    await expect(page.locator("#game-name")).toHaveText("signal-light.zip");
    await expect(page.locator("#play")).toHaveText("Pause");
    await waitFrame(page, before + 4);
    expect(await exportSaves()).toEqual([card, backup]);
  });
}

test("game library imports and removals preserve other tabs' games", async ({ page, context }) => {
  const other = await context.newPage();
  const games = tab => tab.locator("#game-list > li");
  const pick = async tab => {
    await tab.locator("#pick-game").click();
    await expect(tab.locator("#games-dialog")).toBeVisible();
  };
  const selectSavedGame = async (tab, name) => {
    await tab.getByRole("button", { name, exact: true }).click();
    await expect(tab.locator("#game-name")).toHaveText(name);
    await tab.evaluate(async () => (await import("./storage.js")).flush());
  };

  for (const tab of [page, other]) {
    await tab.goto("./");
    await pick(tab);
    await expect(games(tab)).toHaveCount(0);
    await tab.locator("#games-dialog [data-close]").click();
  }
  await select(page, "aes", "comet-catch.neo");
  await page.evaluate(async () => (await import("./storage.js")).flush());
  await pick(page);
  await expect(games(page)).toHaveCount(1);

  await select(other, "mvs", "signal-light.zip");
  await other.evaluate(async () => (await import("./storage.js")).flush());
  await other.reload();
  await pick(other);
  await expect(games(other)).toHaveCount(2);
  await selectSavedGame(other, "comet-catch.neo");
  await pick(other);
  await selectSavedGame(other, "signal-light.zip");

  await page.getByRole("button", { name: "Remove comet-catch.neo", exact: true }).click();
  await page.evaluate(async () => (await import("./storage.js")).flush());
  await other.reload();
  await pick(other);
  await expect(games(other)).toHaveCount(1);
  await selectSavedGame(other, "signal-light.zip");
});

test("two tabs preserve and load independent save-state captures", async ({ page, context }) => {
  const openSavedGame = async tab => {
    await expect(tab.locator("#bios-name")).toHaveText("aes-bios.zip");
    await tab.locator("#pick-game").click();
    await tab.getByRole("button", { name: "comet-catch.neo", exact: true }).click();
    await expect(tab.locator("#play")).toHaveText("Pause");
  };
  const pauseAndOpenStates = async (tab, minimum) => {
    await waitFrame(tab, minimum);
    await tab.locator("#play").click();
    await expect(tab.locator("#play")).toHaveText("Play");
    await tab.locator("#states").click();
    return frame(tab);
  };

  await page.goto("./");
  await select(page, "aes", "comet-catch.neo");
  const firstFrame = await pauseAndOpenStates(page, 4);
  const other = await context.newPage();
  await other.goto("./");
  await openSavedGame(other);
  const secondFrame = await pauseAndOpenStates(other, firstFrame + 8);
  await expect(page.locator("#state-list li")).toHaveCount(0);
  await expect(other.locator("#state-list li")).toHaveCount(0);
  await page.locator("#capture").click();
  await expect(page.locator("#state-list li")).toHaveCount(1);
  await other.locator("#capture").click();
  await expect(other.locator("#state-list li")).toHaveCount(2);

  await page.reload();
  await openSavedGame(page);
  await pauseAndOpenStates(page, 4);
  const loads = page.locator("#state-list").getByRole("button", { name: "Load", exact: true });
  await expect(loads).toHaveCount(2);
  await loads.nth(0).click();
  await expect(page.locator("#state-dialog")).not.toBeVisible();
  expect(await frame(page)).toBe(secondFrame);
  await page.locator("#states").click();
  await loads.nth(1).click();
  await expect(page.locator("#state-dialog")).not.toBeVisible();
  expect(await frame(page)).toBe(firstFrame);
});

test.describe("touch", () => {
  const { defaultBrowserType: _browser, ...mobile } = devices["iPhone 13"];
  test.use(mobile);
  test("loaded landscape caps the selected scale to available space", async ({ page }) => {
    await page.setViewportSize({ width: 900, height: 500 });
    await page.goto("./");
    await select(page, "aes", "comet-catch.neo");
    await waitFrame(page, 4);

    const width = () => page.locator("#video").evaluate(canvas => canvas.getBoundingClientRect().width);
    for (const [scale, expected] of [["3", 356], ["2", 356], ["1", 320]]) {
      await page.locator("#scale").selectOption(scale);
      expect(await width(), `canvas width at ${scale}×`).toBe(expected);
    }
    await page.setViewportSize({ width: 844, height: 390 });
    expect(await width()).toBe(300);
    await page.setViewportSize({ width: 900, height: 298 });
    expect(await width()).toBe(280);
  });

  test("loaded landscape keeps the toolbar clear of touch controls", async ({ page }) => {
    await page.setViewportSize({ width: 750, height: 342 });
    await page.goto("./");
    await select(page, "aes", "comet-catch.neo");
    await waitFrame(page, 4);

    const overlap = await page.locator("#presentation").evaluate(presentation => {
      const toolbar = presentation.querySelector(".toolbar").getBoundingClientRect();
      const video = presentation.querySelector("#video").getBoundingClientRect();
      return [...presentation.querySelectorAll(".touch button")].filter(button => {
        const rect = button.getBoundingClientRect();
        return [toolbar, video].some(area => area.left < rect.right && area.right > rect.left
          && area.top < rect.bottom && area.bottom > rect.top);
      }).map(button => button.textContent);
    });
    expect(overlap).toEqual([]);

    for (const selector of ["#play", "#reset", "#speed", "#select-coin", '[data-system="start"]']) {
      const control = page.locator(selector);
      await control.scrollIntoViewIfNeeded();
      const hit = await control.evaluate(element => {
        const rect = element.getBoundingClientRect();
        return element.contains(document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2));
      });
      expect(hit, selector).toBe(true);
    }
    await page.locator("#play").tap();
    await expect(page.locator("#play")).toHaveText("Play");
  });

  test("loaded landscape fullscreen keeps video clear of the controls", async ({ page }) => {
    await page.setViewportSize({ width: 750, height: 342 });
    await page.goto("./");
    await select(page, "mvs", "signal-light.zip");
    await waitFrame(page, 4);
    await page.locator("#fullscreen").tap();
    await expect.poll(() => page.evaluate(() => document.fullscreenElement?.id)).toBe("presentation");
    await expect(page.locator("#fullscreen")).toHaveText("Exit fullscreen");

    const layout = await page.locator("#presentation").evaluate(presentation => {
      const video = presentation.querySelector("#video").getBoundingClientRect();
      const screen = presentation.querySelector(".screen").getBoundingClientRect();
      const bounds = presentation.getBoundingClientRect();
      const contains = (outer, inner) => outer.left <= inner.left && outer.right >= inner.right
        && outer.top <= inner.top && outer.bottom >= inner.bottom;
      const controls = [...presentation.querySelectorAll(".touch button, .toolbar")];
      return {
        width: video.width,
        contained: contains(screen, video) && contains(bounds, video),
        obscuring: controls.filter(control => {
          const rect = control.getBoundingClientRect();
          return !contains(bounds, rect) || (video.left < rect.right && video.right > rect.left
            && video.top < rect.bottom && video.bottom > rect.top);
        }).map(control => control.textContent),
      };
    });
    expect(layout.width).toBeGreaterThan(320);
    expect(layout.contained).toBe(true);
    expect(layout.obscuring).toEqual([]);
    await page.screenshot({ path: artifact("mvs-landscape-fullscreen.png") });
  });

  test("portrait and landscape with arcade controls", async ({ page }) => {
    await page.goto("./");
    await expect(page.locator("#status")).toBeEmpty();
    await page.screenshot({ path: artifact("mobile-empty.png") });
    await select(page, "mvs", "signal-light.zip");
    await waitFrame(page, 4);
    const before = await page.locator("canvas").evaluate(c => c.toDataURL());
    const cdp = await page.context().newCDPSession(page);
    const hold = async selector => {
      const { x, y, width, height } = await page.locator(selector).boundingBox();
      await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x: x + width / 2, y: y + height / 2 }] });
      const start = await frame(page);
      await waitFrame(page, start + 4);
      await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
    };
    await expect(page.locator("#select-coin")).toHaveText("Coin");
    await hold("#select-coin");
    await hold('[data-system="start"]');
    await expect.poll(() => page.locator("canvas").evaluate(c => c.toDataURL())).not.toBe(before);
    await page.screenshot({ path: artifact("mvs-portrait.png") });
    await page.setViewportSize({ width: 844, height: 390 });
    await expect(page.locator("#dpad")).toBeVisible();
    await expect(page.getByRole("button", { name: "D", exact: true })).toBeVisible();
    const points = [];
    for (const [index, selector] of ["[data-pad='4']", "[data-pad='16']"].entries()) {
      const { x, y, width, height } = await page.locator(selector).boundingBox();
      points.push({ x: x + width / 2, y: y + height / 2, id: index });
    }
    await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: points });
    const input = await page.evaluate(async () => (await import("./controls.js")).sample("mvs").bits[0]);
    expect(input).toBe(20);
    await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
    await expect.poll(() => page.evaluate(async () => (await import("./controls.js")).sample("mvs").bits[0])).toBe(0);
    await page.screenshot({ path: artifact("mvs-landscape.png") });
  });

  test("focused controller buttons send and release guest input", async ({ page }) => {
    await page.goto("./");
    await select(page, "aes", "comet-catch.neo");
    await waitFrame(page, 5);
    const sample = () => page.evaluate(async () => (await import("./controls.js")).sample("aes").bits);

    const start = page.locator('[data-system="start"]');
    await start.focus();
    await page.keyboard.down("Enter");
    expect(await sample()).toEqual([0, 0, 1, 0]);
    await waitFrame(page, await frame(page) + 4);
    await page.keyboard.up("Enter");
    expect(await sample()).toEqual([0, 0, 0, 0]);

    const button = page.locator('[data-pad="16"]');
    await button.focus();
    await page.keyboard.down("Space");
    expect(await sample()).toEqual([16, 0, 0, 0]);
    await expect(button).toHaveAttribute("data-held", "");
    await waitFrame(page, await frame(page) + 4);
    await page.keyboard.up("Space");
    expect(await sample()).toEqual([0, 0, 0, 0]);

    await page.keyboard.down("Space");
    await start.focus();
    expect(await sample()).toEqual([0, 0, 0, 0]);
    await page.keyboard.up("Space");

    await page.locator("#save-data").click();
    const pending = page.waitForEvent("download");
    await page.locator("#export-save").click();
    const card = await readFile(await (await pending).path());
    expect(card[40]).toBe(1);
  });
});

test("rapid mode changes keep the machine, BIOS, controls and preference together", async ({ page }) => {
  await page.goto("./");
  await expect(page.locator("#status")).toBeEmpty();
  const mode = page.locator("#mode");
  await mode.selectOption("mvs");
  await expect(page.locator("#select-coin")).toHaveText("Coin");
  await page.locator("#bios-file").setInputFiles(file("mvs-bios.zip"));
  await expect(page.locator("#bios-name")).toHaveText("mvs-bios.zip");
  await select(page, "aes", "comet-catch.neo");
  await waitFrame(page, 4);

  // Hold each real replacement at the BIOS read to control the interleaving.
  await page.evaluate(() => {
    const arrayBuffer = File.prototype.arrayBuffer;
    window.releaseBios = {};
    File.prototype.arrayBuffer = async function () {
      if (this.name.endsWith("-bios.zip")) {
        await new Promise(resolve => { window.releaseBios[this.name] = resolve; });
      }
      return arrayBuffer.call(this);
    };
  });
  await mode.selectOption("mvs");
  await expect.poll(() => page.evaluate(() => !!window.releaseBios["mvs-bios.zip"])).toBe(true);
  await mode.selectOption("aes");
  await page.evaluate(() => window.releaseBios["mvs-bios.zip"]());
  await expect(page.locator("#bios-name")).toHaveText("mvs-bios.zip");
  await expect(page.locator("#select-coin")).toHaveText("Coin");
  await expect(page.locator('#save-kind option[value="backup"]')).toBeEnabled();

  await expect.poll(() => page.evaluate(() => !!window.releaseBios["aes-bios.zip"])).toBe(true);
  await page.evaluate(() => window.releaseBios["aes-bios.zip"]());
  await expect(page.locator("#bios-name")).toHaveText("aes-bios.zip");
  await expect(mode).toHaveValue("aes");
  await expect(page.locator("#select-coin")).toHaveText("Select");
  await expect(page.locator('#save-kind option[value="backup"]')).toBeDisabled();
  await expect(page.locator("#play")).toHaveText("Pause");
  await expect.poll(() => page.evaluate(async () => (await (await import("./storage.js")).get("preferences")).mode)).toBe("aes");
  await page.reload();
  await expect(page.locator("#bios-name")).toHaveText("aes-bios.zip");
  await expect(mode).toHaveValue("aes");
});

test("input release, speed hold, gamepad mapping and hidden-tab pause", async ({ page }) => {
  await page.addInitScript(() => {
    const fakeButton = () => ({ pressed: false, value: 0 });
    window.testPads = Array.from({ length: 2 }, (_, index) => ({
      index, mapping: "standard", buttons: Array.from({ length: 17 }, fakeButton), axes: [0, 0],
    }));
    Object.defineProperty(navigator, "getGamepads", { value: () => window.testPads });
    Object.defineProperty(document, "hidden", { get: () => window.testHidden === true });
  });
  await page.goto("./");
  await expect(page.locator("#status")).toBeEmpty();
  await select(page, "aes", "comet-catch.neo");
  await waitFrame(page, 4);
  const samples = await page.evaluate(async () => {
    const { sample } = await import("./controls.js");
    window.testPads[0].buttons[9].pressed = true;
    window.testPads[1].buttons[8].pressed = true;
    window.testPads[1].buttons[3].pressed = true;
    window.testPads[0].buttons[5].pressed = true;
    const aes = sample("aes");
    const mvs = sample("mvs");
    window.dispatchEvent(new Event("blur"));
    const released = sample("aes");
    for (const pad of window.testPads) for (const button of pad.buttons) button.pressed = false;
    return { aes, mvs, released };
  });
  expect(samples).toEqual({
    aes: { bits: [0, 128, 9, 0], speed: true },
    mvs: { bits: [0, 128, 1, 2], speed: true },
    released: { bits: [0, 0, 0, 0], speed: false },
  });
  const selector = page.locator("#speed");
  const sample = () => page.evaluate(async () => (await import("./controls.js")).sample("aes"));
  await selector.selectOption("3");
  await selector.focus();
  await page.keyboard.down("f");
  expect((await sample()).speed).toBe(true);
  await expect(page.locator("#video")).toBeFocused();
  const began = await frame(page);
  await page.waitForTimeout(350);
  const fastFrames = await frame(page) - began;
  await page.keyboard.up("f");
  expect((await sample()).speed).toBe(false);
  const released = await frame(page);
  await page.waitForTimeout(350);
  const normalFrames = await frame(page) - released;
  expect(normalFrames).toBeGreaterThan(10);
  expect(fastFrames).toBeGreaterThan(normalFrames * 2.4);
  expect(fastFrames).toBeLessThan(normalFrames * 3.6);

  const speed = page.locator("#hold-speed");
  for (const key of ["Space", "Enter"]) {
    await speed.focus();
    await page.keyboard.down(key);
    expect(await sample()).toEqual({ bits: [0, 0, 0, 0], speed: true });
    await page.keyboard.up(key);
    expect(await sample()).toEqual({ bits: [0, 0, 0, 0], speed: false });
  }
  await speed.focus();
  await page.keyboard.down("Space");
  await page.locator("#video").focus();
  expect((await sample()).speed).toBe(false);
  await page.keyboard.up("Space");

  await page.evaluate(() => {
    window.testHidden = true;
    document.dispatchEvent(new Event("visibilitychange"));
  });
  const hidden = await frame(page);
  await page.waitForTimeout(100);
  expect(await frame(page)).toBe(hidden);
  await page.evaluate(() => {
    window.testHidden = false;
    document.dispatchEvent(new Event("visibilitychange"));
  });
  await waitFrame(page, hidden + 2);
  await page.locator("#play").click();
  const paused = await frame(page);
  await page.evaluate(() => {
    window.testHidden = true;
    document.dispatchEvent(new Event("visibilitychange"));
    window.testHidden = false;
    document.dispatchEvent(new Event("visibilitychange"));
  });
  await page.waitForTimeout(100);
  expect(await frame(page)).toBe(paused);
});

test("MVS card and cabinet exports survive a failed write, mode switch and reload", async ({ page }) => {
  await page.addInitScript(() => {
    const transaction = IDBDatabase.prototype.transaction;
    IDBDatabase.prototype.transaction = function (names, mode, options) {
      if (window.testDenyWrites && mode === "readwrite") throw new DOMException("test write failure", "QuotaExceededError");
      return transaction.call(this, names, mode, options);
    };
  });
  await page.goto("./");
  await expect(page.locator("#status")).toBeEmpty();
  await select(page, "mvs", "signal-light.zip");
  await waitFrame(page, 5);
  await page.evaluate(() => { window.testDenyWrites = true; });
  await tap(page, "1");
  await tap(page, "Enter");
  for (let i = 0; i < 30 && !(await page.locator("#status").textContent()).includes("Local storage failed"); i++) {
    await page.keyboard.down("z");
    await page.waitForTimeout(42);
    await page.keyboard.up("z");
    await page.waitForTimeout(42);
  }
  await expect(page.locator("#status")).toContainText("Local storage failed");
  await page.locator("#save-data").click();
  const exported = async () => {
    const pending = page.waitForEvent("download");
    await page.locator("#export-save").click();
    return readFile(await (await pending).path());
  };
  const card = await exported();
  expect(card[41]).toBeGreaterThan(0);
  expect(card[41]).toBeLessThanOrEqual(9);
  await page.locator("#save-kind").selectOption("backup");
  const cabinet = await exported();
  expect(cabinet.readUInt16BE(40)).toBe(card[41]);
  await page.locator("#save-file").setInputFiles({ name: "memory.ngcard", mimeType: "application/octet-stream", buffer: card });
  await expect(page.locator("#save-dialog .dialog-status")).toContainText("different device");

  await page.locator("#save-dialog [data-close]").click();
  await page.locator("#mode").selectOption("aes");
  await expect(page.locator("#empty")).toBeVisible();
  await expect(page.locator("#bios-name")).toHaveText("No BIOS selected");
  await expect(page.locator("#status")).toContainText("Local storage failed");
  await page.locator("#save-data").click();
  const biosId = cabinet.subarray(8, 40).toString("hex");
  await page.locator("#save-kind").selectOption(`backup:${biosId}`);
  await expect(page.locator("#import-save")).toBeDisabled();
  expect(await exported()).toEqual(cabinet);

  await page.evaluate(() => { window.testDenyWrites = false; });
  await page.locator("#retry-save").click();
  await expect(page.locator("#save-dialog .dialog-status")).toHaveText("Local storage recovered.");
  await expect(page.locator("#save-kind [data-pending]")).toHaveCount(0);
  await page.locator("#save-dialog [data-close]").click();
  await page.locator("#mode").selectOption("mvs");
  await expect(page.locator("#bios-name")).toHaveText("mvs-bios.zip");
  await page.evaluate(async () => (await import("./storage.js")).flush());

  await page.reload();
  await expect(page.locator("#bios-name")).toHaveText("mvs-bios.zip");
  await page.locator("#pick-game").click();
  await page.getByRole("button", { name: "signal-light.zip", exact: true }).click();
  await expect(page.locator("#game-name")).toHaveText("signal-light.zip");
  await page.locator("#save-data").click();
  expect(await exported()).toEqual(card);
  await page.locator("#save-kind").selectOption("backup");
  expect(await exported()).toEqual(cabinet);
  const replacement = Buffer.from(cabinet);
  replacement[41] = 7;
  await page.locator("#save-file").setInputFiles({ name: "cabinet.ngbackup", mimeType: "application/octet-stream", buffer: replacement });
  await expect.poll(async () => (await exported())[41]).toBe(7);
});

test("foreground gameplay holds native speed with bounded Web Audio", async ({ page }) => {
  await page.addInitScript(() => {
    const make = AudioContext.prototype.createBufferSource;
    window.audioStats = { queued: 0, resets: 0, starts: 0, maxLead: 0, lastEnd: 0, context: undefined };
    AudioContext.prototype.createBufferSource = function () {
      const stats = window.audioStats;
      stats.context = this;
      const source = make.call(this);
      const start = source.start;
      const stop = source.stop;
      source.start = function (time) {
        const now = stats.context.currentTime;
        if (stats.lastEnd && time > stats.lastEnd + 0.005) stats.resets++;
        stats.lastEnd = time + source.buffer.duration;
        stats.maxLead = Math.max(stats.maxLead, stats.lastEnd - now);
        stats.queued += source.buffer.duration;
        stats.starts++;
        return start.call(source, time);
      };
      source.stop = function (...args) {
        stats.lastEnd = 0;
        return stop.apply(source, args);
      };
      return source;
    };
  });
  await page.goto("./");
  await expect(page.locator("#status")).toBeEmpty();
  await select(page, "aes", "comet-catch.neo");
  await waitFrame(page, 5);
  await tap(page, "Enter");
  await tap(page, "z");
  await waitFrame(page, 45);
  const stats = async () => page.evaluate(() => {
    const { queued, resets, starts, maxLead, context } = window.audioStats;
    return { time: performance.now(), frame: Number(document.querySelector("canvas").dataset.frame),
      queued, resets, starts, maxLead, context: context?.state };
  });
  const baseline = await stats();
  await page.waitForTimeout(60_000);
  const end = await stats();
  const seconds = (end.time - baseline.time) / 1000;
  const rate = (end.frame - baseline.frame) / seconds;
  const queued = end.queued - baseline.queued;
  console.log(JSON.stringify({ seconds, fps: rate, queuedAudioSeconds: queued,
    queueRestarts: end.resets - baseline.resets, queueBound: end.maxLead,
    audioStarts: end.starts - baseline.starts, audioContext: end.context }));
  expect(end.context).toBe("running");
  expect(rate).toBeGreaterThan(59.6 * 0.95);
  expect(rate).toBeLessThan(59.6 * 1.05);
  expect(end.maxLead).toBeLessThan(0.12);
  expect(Math.abs(queued - seconds)).toBeLessThan(seconds * 0.05);
  expect(end.resets - baseline.resets).toBeLessThan(20);
});

test("a second tab cannot silently replace a newer shared card", async ({ page }) => {
  await page.goto("./");
  await expect(page.locator("#status")).toBeEmpty();
  await select(page, "aes", "comet-catch.neo");
  await waitFrame(page, 4);
  const persisted = await page.evaluate(async () => {
    const db = await new Promise((resolve, reject) => {
      const connection = indexedDB.open("neogeo-rust");
      connection.onsuccess = () => resolve(connection.result);
      connection.onerror = () => reject(connection.error);
    });
    try {
      const card = new Uint8Array(2048).fill(0xff);
      card[0] = 3;
      const changed = db.transaction("local", "readwrite");
      const done = new Promise((resolve, reject) => {
        changed.oncomplete = resolve;
        changed.onerror = reject;
      });
      changed.objectStore("local").put(card, "card");
      await done;
      return card[0];
    } finally {
      db.close();
    }
  });
  await page.locator("#game-file").setInputFiles(file("comet-catch.zip"));
  await expect(page.locator("#game-name")).toHaveText("comet-catch.zip");
  await waitFrame(page, 4);
  await tap(page, "Enter");
  await tap(page, "z");
  await expect(page.locator("#status")).toContainText("Another tab changed");
  await page.locator("#save-data").click();
  const pending = page.waitForEvent("download");
  await page.locator("#export-save").click();
  const card = await readFile(await (await pending).path());
  expect(card[40]).toBe(1);
  const other = await page.context().newPage();
  await other.goto("./");
  const otherCard = await other.evaluate(async () => (await (await import("./storage.js")).get("card"))[0]);
  expect(otherCard).toBe(persisted);
  await other.close();
});

test("a reread adopts the saved device and a stale write leaves preferences writable", async ({ page, context }) => {
  const other = await context.newPage();
  await page.goto("./");
  await other.goto("./");

  const card = tab => tab.evaluate(async () => (await (await import("./storage.js")).get("card"))?.[0]);
  const save = (tab, value) => tab.evaluate(async value => {
    const storage = await import("./storage.js");
    storage.stage("card", new Uint8Array(2048).fill(value));
    await storage.flush();
  }, value);

  expect(await card(other)).toBeUndefined();
  expect(await card(page)).toBeUndefined();
  await save(page, 1);
  expect(await card(other)).toBe(1);
  await save(other, 2);

  await expect(page.evaluate(async () => {
    const storage = await import("./storage.js");
    storage.stage("card", new Uint8Array(2048).fill(3));
    storage.stage("preferences", { display: "pixel" });
    await storage.flush();
  })).rejects.toThrow("Another tab changed this save device");
  expect(await card(page)).toBe(3);
  expect(await card(other)).toBe(2);
  expect(await other.evaluate(async () => (await (await import("./storage.js")).get("preferences")).display)).toBe("pixel");
  await expect(save(page, 3)).rejects.toThrow("Another tab changed this save device");
  expect(await card(other)).toBe(2);
  await other.close();
});
