const { test, describe } = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { start } = require("./helpers");
const { readCatalogCredits } = require("../server");

async function withServer(overrides, fn) {
  const srv = await start(overrides);
  try {
    await fn(srv);
  } finally {
    await srv.close();
  }
}

function catalogue(contents) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "credits-"));
  const file = path.join(dir, "own-models.json");
  fs.writeFileSync(file, typeof contents === "string" ? contents : JSON.stringify(contents));
  return file;
}

const GOOD = {
  version: 1,
  translation: [
    { from: "en", to: "hu", path: "mt/opus-mt-en-hu", licence: "CC-BY-4.0", credit: "Helsinki-NLP (OPUS-MT)" },
    { from: "hu", to: "en", path: "mt/opus-mt-hu-en", licence: "CC-BY-4.0", credit: "Helsinki-NLP (OPUS-MT)" },
  ],
  voices: [{ id: "hu_HU-anna-medium", lang: "hu", path: "voices/anna", licence: "CC-BY-4.0", credit: "Piper voice anna (rhasspy)", f0_hz: 192 }],
};

describe("credits", () => {
  test("without the engine: nothing to credit", () =>
    withServer({}, async (srv) => {
      const body = await (await fetch(srv.http + "/api/credits")).json();
      assert.deepEqual(body, { items: [] });
    }));

  test("the engine alone: recognition and its runtime, no own models", () =>
    withServer({ engineBridge: "127.0.0.1:1" }, async (srv) => {
      const { items, incomplete } = await (await fetch(srv.http + "/api/credits")).json();
      assert.equal(incomplete, undefined);
      assert.deepEqual(items.map((i) => i.kind), ["recognition", "library", "library"]);
      assert.ok(items.every((i) => i.name && i.licence && i.credit));
      assert.ok(!items.some((i) => /eSpeak/.test(i.name)), "eSpeak NG is only listed with the own models");
    }));

  test("with own models: each model and voice with licence and author; one line for directions of the same model", () =>
    withServer({ engineBridge: "127.0.0.1:1", ownModelsCatalog: catalogue(GOOD) }, async (srv) => {
      const { items, incomplete } = await (await fetch(srv.http + "/api/credits")).json();
      assert.equal(incomplete, undefined);
      const t = items.filter((i) => i.kind === "translation");
      assert.equal(t.length, 1, "same author and licence: listed once");
      assert.equal(t[0].licence, "CC-BY-4.0");
      const v = items.filter((i) => i.kind === "voice");
      assert.deepEqual(v, [{ kind: "voice", name: "hu_HU-anna-medium (hu)", licence: "CC-BY-4.0", credit: "Piper voice anna (rhasspy)" }]);
      assert.ok(items.some((i) => /eSpeak NG/.test(i.name) && i.licence === "GPL-3.0-or-later"));
      assert.ok(items.some((i) => i.name === "candle"));
      // Nothing from the catalogue beyond what is shown (no paths).
      assert.ok(!JSON.stringify(items).includes("mt/opus-mt"));
    }));

  test("a broken catalogue is reported as incomplete, never as a shorter complete list", async () => {
    const cases = {
      "not JSON": "{",
      "JSON null": "null",
      "wrong version": { ...GOOD, version: 2 },
      "translation without licence": { ...GOOD, translation: [{ ...GOOD.translation[0], licence: "" }] },
      "voice without credit": { ...GOOD, voices: [{ ...GOOD.voices[0], credit: undefined }] },
      "licence not text": { ...GOOD, voices: [{ ...GOOD.voices[0], licence: 4 }] },
      "control characters": { ...GOOD, voices: [{ ...GOOD.voices[0], credit: "a\u0007b" }] },
      "over-long credit": { ...GOOD, voices: [{ ...GOOD.voices[0], credit: "x".repeat(401) }] },
      "null entry": { ...GOOD, translation: [null] },
      "too many entries": { version: 1, translation: [], voices: Array.from({ length: 513 }, (_, i) => ({ ...GOOD.voices[0], id: `v${i}` })) },
    };
    for (const [name, contents] of Object.entries(cases)) {
      const logs = [];
      assert.equal(readCatalogCredits(catalogue(contents), (m) => logs.push(m)), null, name);
      assert.equal(logs.length, 1, name);
      await withServer({ engineBridge: "127.0.0.1:1", ownModelsCatalog: catalogue(contents) }, async (srv) => {
        const body = await (await fetch(srv.http + "/api/credits")).json();
        assert.equal(body.incomplete, true, name);
        assert.ok(!body.items.some((i) => i.kind === "translation" || i.kind === "voice"), name);
      });
    }
  });

  test("a missing, oversized or directory catalogue is incomplete", async () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "credits-"));
    const big = path.join(dir, "big.json");
    fs.writeFileSync(big, " ".repeat(1024 * 1024 + 1));
    for (const file of [path.join(dir, "missing.json"), big, dir]) {
      assert.equal(readCatalogCredits(file), null, file);
    }
  });

  test("a catalogue with no models is complete and empty", () => {
    assert.deepEqual(readCatalogCredits(catalogue({ version: 1 })), []);
  });

  test("credits is not rate limited and does not leak keys", () =>
    withServer({ rateLimitPerMinute: 1, geminiApiKey: "gm-secret-test", engineBridge: "127.0.0.1:1", ownModelsCatalog: catalogue(GOOD) }, async (srv) => {
      for (let i = 0; i < 3; i++) {
        const r = await fetch(srv.http + "/api/credits");
        assert.equal(r.status, 200);
        assert.ok(!(await r.text()).includes("gm-secret-test"));
      }
    }));
});
