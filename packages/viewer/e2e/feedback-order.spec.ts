import { expect, test } from "@playwright/test";
import { cpSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { EXAMPLE_PATCH, serve, xpl as run, type Served } from "./cli.js";

test("a delayed disk refresh cannot replace a newer outcome in the panel, browser or exports", async ({
  page,
}) => {
  test.setTimeout(180_000);
  const repo = fileURLToPath(new URL("../../..", import.meta.url));
  const root = mkdtempSync(join(tmpdir(), "xpl-feedback-order-"));
  cpSync(join(repo, "fixtures/ts-jobrunner"), root, { recursive: true });
  const xpl = async (args: string[]) => {
    const { code, out, err } = await run(root, args);
    expect(code, err).toBe(0);
    return out;
  };
  let server: Served | undefined;
  let release = () => {};
  try {
    await xpl(["index", "--precise", "off"]);
    await xpl(["new", "demo", "--title", "Job runner"]);
    await xpl(["apply", "demo", EXAMPLE_PATCH]);
    server = await serve(root, ["view", "demo", "--port", "0", "--no-open"]);
    const url = server.url;
    // Observe completion of the real response body, without replacing its data or our modules.
    await page.addInitScript(() => {
      const json = Response.prototype.json;
      Response.prototype.json = async function () {
        const value = await json.call(this);
        if (this.url.endsWith("/api/requests")) {
          document.documentElement.dataset.feedbackReads = String(
            Number(document.documentElement.dataset.feedbackReads ?? 0) + 1,
          );
        }
        return value;
      };
    });
    await page.goto(url);
    await page.waitForFunction(() => !!window.__xpl);
    await page.evaluate(() => window.__xpl!.select(["sym:src/runner.ts#Runner.dispatch"]));
    await page.getByRole("button", { name: /^Feedback/ }).click();
    const panel = page.getByRole("dialog", { name: "Reader feedback" });
    await panel.getByLabel("Feedback note").fill("Explain the retry limit.");
    await panel.getByRole("button", { name: "Save for later", exact: true }).click();
    await expect(panel.getByRole("status")).toContainText("Saved. The author sees it");
    const original = JSON.parse(await xpl(["feedback", "demo", "--json"])).requests[0];
    const updates = join(tmpdir(), `xpl-outcomes-${original.id}.json`);
    const record = async (reason: string) => {
      writeFileSync(
        updates,
        JSON.stringify([
          { id: original.id, context: original.context, status: "unresolved", reason },
        ]),
      );
      await xpl(["feedback", "demo", "--outcomes", updates]);
    };
    try {
      for (const reason of ["First pass.", "Second pass.", "Old revision three."])
        await record(reason);
      await panel.getByRole("button", { name: "Close feedback" }).click();
      const delayed = new Promise<void>((resolve) => {
        release = resolve;
      });
      let captured = () => {};
      const capturedResponse = new Promise<void>((resolve) => {
        captured = resolve;
      });
      await page.route(
        "**/api/requests",
        async (route) => {
          const response = await route.fetch();
          expect((await response.json()).requests[0].outcome.revision).toBe(3);
          captured();
          await delayed;
          await route.fulfill({ response });
        },
        { times: 1 },
      );
      await page.getByRole("button", { name: /^Feedback/ }).click();
      await capturedResponse;
      await record("New revision four must survive.");
      await panel.getByRole("button", { name: "Close feedback" }).click();
      await page.getByRole("button", { name: /^Feedback/ }).click();
      await expect(panel.locator(".feedback-list")).toContainText(
        "New revision four must survive.",
      );
      const reads = Number(await page.locator("html").getAttribute("data-feedback-reads"));
      release();
      await expect(page.locator("html")).toHaveAttribute("data-feedback-reads", String(reads + 1));
      await expect(panel.locator(".feedback-list")).toContainText(
        "New revision four must survive.",
      );
      const [download] = await Promise.all([
        page.waitForEvent("download"),
        page.getByRole("button", { name: "Export feedback JSON" }).click(),
      ]);
      const exported = JSON.parse(readFileSync((await download.path())!, "utf8"));
      expect(exported.requests[0].outcome).toMatchObject({
        revision: 4,
        status: "unresolved",
        reason: "New revision four must survive.",
      });
      await page.reload();
      await page.getByRole("button", { name: /^Feedback/ }).click();
      await expect(panel.locator(".feedback-list")).toContainText(
        "New revision four must survive.",
      );
      expect(
        JSON.parse(await xpl(["feedback", "demo", "--json"])).requests[0].outcome.revision,
      ).toBe(4);
    } finally {
      rmSync(updates, { force: true });
    }
  } finally {
    release();
    await server?.close();
    rmSync(root, { recursive: true, force: true });
  }
});
