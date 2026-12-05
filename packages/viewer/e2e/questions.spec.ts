import { expect, test } from "@playwright/test";
import { cpSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { randomUUID } from "node:crypto";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { hashText, validateFeedbackAnswer } from "@xpl/core";
import { byId, openBundle, CHANGE_BUNDLE, readEmbeddedBundle } from "./helpers.js";
import { EXAMPLE_PATCH, requestsOf, serve, stubClaude, xpl, type Served } from "./cli.js";

/** What the stand-in for Claude answers: one line of the recorded queue source. */
const EVIDENCE = {
  text: "Queue holds pending jobs.",
  references: [
    {
      file: "src/queue.ts",
      side: "head",
      fromLine: 1,
      toLine: 2,
      quote: "export interface Job {\n  id: string;",
    },
  ],
};

/**
 * `xpl service start` on a copy of the TS fixture: with `claude`, its backend is that stand-in for Claude Code;
 * with `real`, the installed Claude Code (and $XPL_TEST_CLAUDE_SKILL_DIR, else the installed skill); else none.
 */
async function service(claude?: ReturnType<typeof stubClaude>, real = false) {
  const root = mkdtempSync(join(tmpdir(), "xpl-questions-browser-"));
  const skill = mkdtempSync(join(tmpdir(), "xpl-questions-skill-"));
  cpSync(resolve("../../fixtures/ts-jobrunner"), root, {
    recursive: true,
    filter: (path) => !/[\\/](\.explainer|node_modules)([\\/]|$)/.test(path),
  });
  const cmd = async (...args: string[]) => (await xpl(root, args)).code;
  let server: Served | undefined;
  const remove = () => {
    for (const dir of [root, skill, ...(claude ? [claude.dir] : [])])
      rmSync(dir, { recursive: true, force: true });
  };
  try {
    expect(await cmd("index", "--precise", "off")).toBe(0);
    expect(await cmd("new", "demo")).toBe(0);
    expect(await cmd("apply", "demo", EXAMPLE_PATCH)).toBe(0);
    const backend: string[] = [];
    if (claude) {
      expect(await cmd("skill", "install", "--dir", join(skill, "code-explainer"))).toBe(0);
      backend.push("--backend", "claude", "--skill-dir", join(skill, "code-explainer"));
    } else if (real) {
      backend.push("--backend", "claude", "--job-timeout", "60");
      if (process.env.XPL_TEST_CLAUDE_SKILL_DIR)
        backend.push("--skill-dir", process.env.XPL_TEST_CLAUDE_SKILL_DIR);
    }
    server = await serve(
      root,
      ["service", "start", "demo", "--port", "0", ...backend],
      claude?.env ?? {},
    );
    const url = server.url;
    return {
      root,
      cmd,
      server,
      /** The question jobs of the guide (GET /api/answers). */
      async answers(): Promise<unknown[]> {
        return (await (await fetch(new URL("api/answers", url))).json()).jobs;
      },
      async close() {
        await server!.close();
        remove();
      },
    };
  } catch (error) {
    await server?.close();
    remove();
    throw error;
  }
}

async function exportFeedback(page: import("@playwright/test").Page) {
  const downloading = page.waitForEvent("download");
  await page.getByRole("button", { name: "Export feedback JSON" }).click();
  const path = await (await downloading).path();
  expect(path).not.toBeNull();
  return readFileSync(path!, "utf8");
}

test("an offline element question remains pending, reloads and imports without duplicates", async ({
  page,
}) => {
  await openBundle(page, "view:dispatch");
  await byId(page, "sym:src/runner.ts#Runner.dispatch").click();
  await page.getByRole("button", { name: "Ask a question", exact: true }).click();
  const panel = page.getByRole("dialog", { name: "Reader feedback" });
  await panel.getByLabel("Feedback note").fill("Why does dispatch wait for a free worker?");
  // a page with no local service cannot reach an agent: it saves the question for the author
  await expect(panel.getByRole("button", { name: "Ask a question", exact: true })).toHaveCount(0);
  await panel.getByRole("button", { name: "Save for the author", exact: true }).click();
  await expect(panel.getByRole("status")).toHaveText(
    "Saved in this browser. Export it and send the file to the author.",
  );
  await expect(panel.locator(".feedback-list > li")).toHaveCount(1);
  const downloading = page.waitForEvent("download");
  await panel.getByRole("button", { name: "Export feedback JSON" }).click();
  const path = await (await downloading).path();
  expect(path).not.toBeNull();
  const contents = readFileSync(path!, "utf8");
  const feedback = JSON.parse(contents);
  expect(feedback.requests).toHaveLength(1);
  expect(feedback.requests[0]).toMatchObject({
    kind: "explain",
    note: "Why does dispatch wait for a free worker?",
    outcome: { status: "pending" },
  });
  await page.reload();
  await page.getByRole("button", { name: /^Feedback/ }).click();
  await expect(panel).toContainText("Why does dispatch wait for a free worker?");
  for (let i = 0; i < 2; i++) {
    await panel.getByLabel("Import feedback JSON").setInputFiles({
      name: "feedback.json",
      mimeType: "application/json",
      buffer: Buffer.from(contents),
    });
    await expect(panel.getByRole("status")).toContainText("Imported feedback");
  }
  await expect(panel.locator(".feedback-list > li")).toHaveCount(1);
});

for (const width of [1440, 390])
  test(`live question retry, exact reference, reload and portable history at ${width}px`, async ({
    page,
  }) => {
    const claude = stubClaude(EVIDENCE);
    claude.plan(1, "fail Answer backend failed; retry this question.");
    claude.plan(2, "wait finish");
    const finish = () => claude.release("finish");
    const app = await service(claude);
    try {
      await page.setViewportSize({ width, height: 844 });
      const before = readFileSync(join(app.root, ".explainer/demo.explainer.json"), "utf8");
      await page.goto(app.server.url + "?mode=explore&view=view:overview");
      await page.waitForFunction(() => !!window.__xpl);
      await page.evaluate(() => window.__xpl!.select(["file:src/queue.ts"]));
      await page.getByRole("button", { name: "Ask a question", exact: true }).click();
      const panel = page.getByRole("dialog", { name: "Reader feedback" });
      await panel.getByLabel("Feedback note").fill("How does the queue hold jobs?");
      await expect(page.getByTestId("connection-status")).toContainText("Connected");
      await panel.getByRole("button", { name: "Ask a question", exact: true }).click();
      await expect(panel.locator('[data-job-state="failed"]')).toContainText(
        "Answer backend failed",
      );
      await panel.getByRole("button", { name: "Retry question" }).click();
      await expect(panel.locator('[data-job-state="running"]')).toContainText(
        "Starting configured Claude Code with frozen question source",
      );
      finish();
      await expect(panel.getByRole("region", { name: "Answer", exact: true })).toContainText(
        "Queue holds pending jobs.",
      );
      await panel.getByRole("button", { name: "src/queue.ts, lines 1–2", exact: true }).click();
      const code = page.locator('.pane[data-file="src/queue.ts"][data-side="head"]');
      await expect(code).toBeVisible();
      await expect(code.locator(".cm-selectionBackground").first()).toBeVisible();
      await expect
        .poll(() => page.evaluate(() => window.__xpl!.state().cursor))
        .toMatchObject({ file: "src/queue.ts", fromLine: 1, toLine: 2 });
      await page.getByRole("button", { name: /^Feedback/ }).click();
      const exported = await exportFeedback(page);
      expect(JSON.parse(exported).requests[0].answers).toHaveLength(1);
      await page.reload();
      await page.getByRole("button", { name: /^Feedback/ }).click();
      await expect(panel.getByRole("region", { name: "Answer", exact: true })).toContainText(
        "Queue holds pending jobs.",
      );
      for (let i = 0; i < 2; i++) {
        await panel.getByLabel("Import feedback JSON").setInputFiles({
          name: "feedback.json",
          mimeType: "application/json",
          buffer: Buffer.from(exported),
        });
        await expect(panel.getByRole("status")).toContainText("Imported feedback");
      }
      await expect(panel.locator(".feedback-list > li")).toHaveCount(1);
      await expect(panel.getByRole("region", { name: "Answer", exact: true })).toHaveCount(1);
      expect(JSON.parse(await exportFeedback(page))).toEqual(JSON.parse(exported));
      expect((await requestsOf(app.root, "demo"))[0]?.outcome.status).toBe("pending");
      expect(claude.calls()).toBe(2);
      expect(readFileSync(join(app.root, ".explainer/demo.explainer.json"), "utf8")).toBe(before);
      expect(await panel.evaluate((el) => el.getBoundingClientRect().right)).toBeLessThanOrEqual(
        width,
      );
    } finally {
      finish();
      await app.close();
    }
  });

test("running and queued questions can be cancelled without publishing answers", async ({
  page,
}) => {
  // Both runs last until they are cancelled.
  const claude = stubClaude(EVIDENCE);
  claude.plan(1, "wait never");
  claude.plan(2, "wait never");
  const app = await service(claude);
  try {
    await page.goto(app.server.url + "?mode=explore");
    await page.waitForFunction(() => !!window.__xpl);
    await page.evaluate(() => window.__xpl!.select(["file:src/queue.ts"]));
    await page.getByRole("button", { name: /^Feedback/ }).click();
    const panel = page.getByRole("dialog", { name: "Reader feedback" });
    await expect(page.getByTestId("connection-status")).toContainText("Connected");
    for (const question of ["How does the queue work?", "Why does it hold jobs?"]) {
      await panel.getByLabel("Feedback note").fill(question);
      await panel.getByRole("button", { name: "Ask a question", exact: true }).click();
    }
    await expect(panel.locator('[data-job-state="running"]')).toHaveCount(1);
    const queued = panel.locator('[data-job-state="queued"]');
    await expect(queued).toHaveCount(1);
    await queued.getByRole("button", { name: "Cancel question" }).click();
    await panel
      .locator('[data-job-state="running"]')
      .getByRole("button", { name: "Cancel question" })
      .click();
    await expect(panel.locator('[data-job-state="cancelled"]')).toHaveCount(2);
    await page.reload();
    await page.getByRole("button", { name: /^Feedback/ }).click();
    await expect(panel.locator('[data-job-state="cancelled"]')).toHaveCount(2);
    await expect(panel.getByRole("region", { name: "Answer", exact: true })).toHaveCount(0);
    expect(
      (await requestsOf(app.root, "demo")).map((r) => [r.outcome.status, r.answers ?? []]),
    ).toEqual([
      ["pending", []],
      ["pending", []],
    ]);
  } finally {
    await app.close();
  }
});

for (const changed of ["source", "guide"] as const)
  test(`a ${changed} change during answering retains the snapshot and warns before source navigation`, async ({
    page,
  }) => {
    const claude = stubClaude(EVIDENCE);
    claude.plan(1, "wait finish");
    const finish = () => claude.release("finish");
    const app = await service(claude);
    try {
      await page.goto(app.server.url + "?mode=explore");
      await page.waitForFunction(() => !!window.__xpl);
      await page.evaluate(() => window.__xpl!.select(["file:src/queue.ts"]));
      await page.getByRole("button", { name: /^Feedback/ }).click();
      const panel = page.getByRole("dialog", { name: "Reader feedback" });
      await expect(page.getByTestId("connection-status")).toContainText("Connected");
      await panel.getByLabel("Feedback note").fill("What does this queue hold?");
      await panel.getByRole("button", { name: "Ask a question", exact: true }).click();
      await expect(panel.locator('[data-job-state="running"]')).toHaveCount(1);
      if (changed === "source") {
        const file = join(app.root, "src/queue.ts");
        writeFileSync(file, "// source moved during answer\n" + readFileSync(file, "utf8"));
      } else {
        const patch = join(tmpdir(), `xpl-question-${randomUUID()}.json`);
        try {
          writeFileSync(
            patch,
            JSON.stringify({
              nodes: [{ id: "file:src/queue.ts", summary: "Author changed this explanation." }],
            }),
          );
          expect(await app.cmd("apply", "demo", patch, "--actor", "user")).toBe(0);
        } finally {
          rmSync(patch);
        }
      }
      finish();
      await expect(panel).toContainText("Outdated context:");
      await expect(panel.getByRole("region", { name: "Answer", exact: true })).toContainText(
        "Queue holds pending jobs.",
      );
      if (changed === "source") {
        await expect(page.locator('.pane[data-file="src/queue.ts"] .cm-content')).toContainText(
          "source moved during answer",
        );
        await panel.getByRole("button", { name: "src/queue.ts, lines 1–2", exact: true }).click();
        await expect(panel.getByLabel("Highlighted recorded source")).toHaveText(
          "export interface Job {\n  id: string;",
        );
        await expect(panel).toContainText("Current source differs");
      }
      const requests = await requestsOf(app.root, "demo");
      expect(requests[0]?.answers?.[0]?.context).toEqual(requests[0]?.context);
      expect(requests[0]?.outcome.status).toBe("pending");
    } finally {
      finish();
      await app.close();
    }
  });

test("an unavailable managed backend saves the question on disk for the explicit offline pass", async ({
  page,
}) => {
  const app = await service();
  try {
    await page.goto(app.server.url + "?mode=explore");
    await page.waitForFunction(() => !!window.__xpl);
    await page.evaluate(() => window.__xpl!.select(["file:src/queue.ts"]));
    await page.getByRole("button", { name: /^Feedback/ }).click();
    const panel = page.getByRole("dialog", { name: "Reader feedback" });
    await expect(page.getByTestId("connection-status")).toContainText("Connected");
    await panel.getByLabel("Feedback note").fill("How does this queue hold jobs?");
    await panel.getByRole("button", { name: "Ask a question", exact: true }).click();
    await expect(panel.getByRole("status")).toContainText("Saved for later");
    await expect(panel.getByRole("status")).toContainText("/code-explainer feedback");
    expect(await requestsOf(app.root, "demo")).toHaveLength(1);
    expect((await requestsOf(app.root, "demo"))[0]?.outcome.status).toBe("pending");
    expect(await app.answers()).toEqual([]);
  } finally {
    await app.close();
  }
});

test("a connected worker answers live when browser storage refuses writes", async ({ page }) => {
  const claude = stubClaude(EVIDENCE);
  const app = await service(claude);
  try {
    await page.addInitScript(() => {
      Storage.prototype.setItem = () => {
        throw new DOMException("Full", "QuotaExceededError");
      };
    });
    await page.goto(app.server.url + "?mode=explore");
    await page.waitForFunction(() => !!window.__xpl);
    await page.evaluate(() => window.__xpl!.select(["file:src/queue.ts"]));
    await expect(page.getByTestId("connection-status")).toContainText("Connected");
    await page.getByRole("button", { name: /^Feedback/ }).click();
    const panel = page.getByRole("dialog", { name: "Reader feedback" });
    await panel.getByLabel("Feedback note").fill("How does the queue hold jobs?");
    await panel.getByRole("button", { name: "Ask a question", exact: true }).click();
    await expect(panel.getByRole("alert")).toContainText("Browser storage unavailable");
    await expect(panel.getByRole("region", { name: "Answer", exact: true })).toContainText(
      "Queue holds pending jobs.",
    );
    expect((await requestsOf(app.root, "demo"))[0]?.answers).toHaveLength(1);
    expect(claude.calls()).toBe(1);
  } finally {
    await app.close();
  }
});

test("a disconnected service keeps the question in browser feedback through reload", async ({
  page,
}) => {
  const app = await service(stubClaude(EVIDENCE));
  try {
    await page.goto(app.server.url + "?mode=explore");
    await page.waitForFunction(() => !!window.__xpl);
    await page.evaluate(() => window.__xpl!.select(["file:src/queue.ts"]));
    await expect(page.getByTestId("connection-status")).toContainText("Connected");
    await page.route("**/api/**", (route) => route.abort("connectionrefused"));
    await page.getByRole("button", { name: /^Feedback/ }).click();
    const panel = page.getByRole("dialog", { name: "Reader feedback" });
    await panel
      .getByLabel("Feedback note")
      .fill("What happens while this service is disconnected?");
    await panel.getByRole("button", { name: "Ask a question", exact: true }).click();
    await expect(panel.getByRole("status")).toContainText("Saved for later");
    await expect(panel.getByRole("status")).toContainText("--import feedback.json");
    const exported = JSON.parse(await exportFeedback(page));
    expect(exported.requests[0]).toMatchObject({
      note: "What happens while this service is disconnected?",
      outcome: { status: "pending" },
    });
    expect(await requestsOf(app.root, "demo")).toHaveLength(0);
    expect(await app.answers()).toEqual([]);
    await page.reload();
    await page.getByRole("button", { name: /^Feedback/ }).click();
    await expect(panel.locator(".feedback-list > li")).toHaveCount(1);
    expect(JSON.parse(await exportFeedback(page))).toEqual(exported);
  } finally {
    await app.close();
  }
});

test("real installed Claude returns a source-linked answer in the reader session", async ({
  page,
}) => {
  test.skip(process.env.XPL_TEST_CLAUDE_ANSWER !== "1", "Opt-in provider proof");
  test.setTimeout(90_000);
  const app = await service(undefined, true);
  try {
    const before = readFileSync(join(app.root, ".explainer/demo.explainer.json"), "utf8");
    await page.goto(app.server.url + "?mode=explore");
    await page.waitForFunction(() => !!window.__xpl);
    await page.evaluate(() => window.__xpl!.select(["file:src/queue.ts"]));
    await page.getByRole("button", { name: /^Feedback/ }).click();
    const panel = page.getByRole("dialog", { name: "Reader feedback" });
    await expect(page.getByTestId("connection-status")).toContainText("Connected");
    await panel
      .getByLabel("Feedback note")
      .fill("What does Queue.push do? Answer briefly and cite its exact source lines.");
    await panel.getByRole("button", { name: "Ask a question", exact: true }).click();
    await expect(panel.locator(".answer-attempt")).toHaveAttribute("data-job-state", "completed", {
      timeout: 70_000,
    });
    const answer = panel.getByRole("region", { name: "Answer", exact: true });
    await expect(answer).toContainText("push");
    await expect(answer.locator(".answer-evidence button").first()).toBeVisible();
    await answer.locator(".answer-evidence button").first().click();
    await expect(page.locator(".cm-selectionBackground").first()).toBeVisible();
    expect(readFileSync(join(app.root, ".explainer/demo.explainer.json"), "utf8")).toBe(before);
  } finally {
    await app.close();
  }
});

for (const side of ["head", "base"] as const)
  test(`a code selection captures exact ${side} lines and opens an imported answer reference`, async ({
    page,
  }) => {
    await openBundle(page, "view:dispatch", CHANGE_BUNDLE);
    await byId(page, "concept:retry-policy").click();
    const pane = page.locator(`.pane[data-file="src/runner.ts"][data-side="${side}"]`);
    await expect(pane).toBeVisible();
    await pane.locator('.cm-line[data-line="76"]').click();
    await page.keyboard.press("Home");
    await page.keyboard.press("Shift+ArrowDown");
    await page.keyboard.press("Shift+ArrowDown");
    await pane.getByRole("button", { name: "Ask about selected lines" }).click();
    const panel = page.getByRole("dialog", { name: "Reader feedback" });
    await panel.getByLabel("Feedback note").fill("Why did this retry wait?");
    await panel.getByRole("button", { name: "Save for the author", exact: true }).click();
    await expect(panel.getByRole("status")).toContainText("Saved in this browser");
    const feedback = JSON.parse(await exportFeedback(page));
    expect(feedback.requests[0].range).toEqual({
      file: "src/runner.ts",
      fromLine: 76,
      toLine: 77,
      side,
    });
    const bundle = readEmbeddedBundle(CHANGE_BUNDLE).bundle;
    const source = (side === "base" ? bundle.baseFiles : bundle.files) as Record<string, string>;
    const text = source["src/runner.ts"]!;
    const quote =
      side === "base"
        ? "        const backoff = this.config.retry.baseDelayMs * attempts;\n        await this.queue.requeue(job, backoff);"
        : "        await this.queue.requeue(\n          job,";
    const answer = validateFeedbackAnswer(
      {
        text: "Retry waits before dispatching again.",
        references: [{ file: "src/runner.ts", side, fromLine: 76, toLine: 77, quote }],
      },
      feedback.requests[0],
      [{ file: "src/runner.ts", side, text, hash: hashText(text) }],
      "imported-answer",
      "2026-10-05T12:00:00.000Z",
    );
    feedback.requests[0].answers = [answer];
    await panel.getByLabel("Import feedback JSON").setInputFiles({
      name: "answer.json",
      mimeType: "application/json",
      buffer: Buffer.from(JSON.stringify(feedback)),
    });
    await expect(panel.getByRole("region", { name: "Answer", exact: true })).toContainText(
      "Retry waits before dispatching again.",
    );
    await expect(panel.getByText("Answered", { exact: true })).toBeVisible();
    await expect(panel).toContainText("Waiting for the author");
    expect(JSON.parse(await exportFeedback(page)).requests[0].outcome).toEqual(
      feedback.requests[0].outcome,
    );
    await panel
      .getByRole("button", {
        name: `src/runner.ts, lines 76–77${side === "base" ? " (before the change)" : ""}`,
        exact: true,
      })
      .click();
    await expect
      .poll(() => page.evaluate(() => window.__xpl!.state().cursor))
      .toMatchObject({
        file: "src/runner.ts",
        fromLine: 76,
        toLine: 77,
        ...(side === "base" ? { side: "base" } : {}),
      });
    await expect(pane.locator(".cm-selectionBackground").first()).toBeVisible();
  });

test("an answer shows on the map: the boxes whose code holds its evidence", async ({ page }) => {
  const app = await service(stubClaude(EVIDENCE));
  try {
    await page.goto(app.server.url + "?mode=explore&view=view:overview");
    await page.waitForFunction(() => !!window.__xpl);
    await page.evaluate(() => window.__xpl!.select(["file:src/worker.ts"]));
    await page.getByRole("button", { name: "Ask a question", exact: true }).click();
    const panel = page.getByRole("dialog", { name: "Reader feedback" });
    await panel.getByLabel("Feedback note").fill("Where are jobs kept?");
    await expect(page.getByTestId("connection-status")).toContainText("Connected");
    await panel.getByRole("button", { name: "Ask a question", exact: true }).click();
    const answer = panel.getByRole("region", { name: "Answer", exact: true });
    await expect(answer).toContainText("Queue holds pending jobs.");
    // the evidence is in src/queue.ts, which the overview draws inside the Scheduling group
    await answer.getByRole("button", { name: "Show on the map" }).click();
    await expect
      .poll(() => page.evaluate(() => window.__xpl!.state().selection))
      .toEqual(["grp:scheduling"]);
    await expect(byId(page, "grp:scheduling")).toHaveClass(/is-selected/);
  } finally {
    await app.close();
  }
});
