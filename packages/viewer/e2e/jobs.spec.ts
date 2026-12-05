/** A stand-in for Claude Code behind a real `xpl service start --backend claude` (e2e/bin/claude). No agent runs. */
import { cpSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { test, expect } from "@playwright/test";
import { artifactIdentity, type ViewerBundle } from "@xpl/core";
import { watchProblems } from "./helpers.js";
import { requestsOf, serve, stubClaude, xpl, type Served } from "./cli.js";

for (const width of [1440, 390])
  test(`readable job review and search/map controls coexist at ${width}px`, async ({ page }) => {
    const root = mkdtempSync(join(tmpdir(), "xpl-jobs-browser-"));
    const cmd = (...args: string[]) => xpl(root, args);
    cpSync(resolve("../../fixtures/ts-jobrunner"), root, {
      recursive: true,
      filter: (p) => !/[\\/](\.explainer|node_modules)([\\/]|$)/.test(p),
    });
    const elementId = "file:src/queue.ts";
    const proposal = (summary: string) => ({
      nodes: [
        {
          id: elementId,
          label: "Dispatch queue",
          summary,
          detail: "The **queue** stores jobs until dispatch.",
          anchors: [
            {
              file: "src/queue.ts",
              symbol: "Queue",
              span: { from: 0, to: 8 },
              role: "definition",
            },
          ],
        },
      ],
    });
    // Run 1 fails as a rate limit, run 2 waits for `release`, run 3 runs until it is cancelled.
    const claude = stubClaude([
      {
        id: "original",
        patch: proposal("The queue holds pending jobs until the runner takes them."),
      },
      { id: "reject-me", patch: proposal("The queue sends each job to the runner.") },
    ]);
    claude.plan(1, "fail Claude Code is rate limited. Wait and retry.");
    claude.plan(2, "wait release");
    claude.plan(3, "wait never");
    const release = () => claude.release("release");
    const skill = mkdtempSync(join(tmpdir(), "xpl-jobs-skill-"));
    let server: Served | undefined;
    try {
      const indexed = await cmd("index", "--precise", "off");
      expect(indexed.code, indexed.err).toBe(0);
      expect((await cmd("new", "demo")).code).toBe(0);
      const patch = join(root, ".explainer", "initial-patch.json");
      writeFileSync(
        patch,
        JSON.stringify({
          nodes: [
            {
              id: elementId,
              label: "Pending queue",
              summary: "Queue holds pending jobs.",
              detail: "The **queue** stores jobs before dispatch.",
              anchors: [
                {
                  file: "src/queue.ts",
                  symbol: "Queue",
                  span: { from: 0, to: 4 },
                  role: "definition",
                },
              ],
            },
          ],
          views: [
            {
              id: "view:queue",
              type: "graph",
              title: "Queue",
              include: [elementId],
              edgeKinds: [],
            },
          ],
        }),
      );
      expect((await cmd("apply", "demo", patch)).code).toBe(0);
      expect((await cmd("skill", "install", "--dir", join(skill, "code-explainer"))).code).toBe(0);
      server = await serve(
        root,
        [
          "service",
          "start",
          "demo",
          "--port",
          "0",
          "--backend",
          "claude",
          "--skill-dir",
          join(skill, "code-explainer"),
        ],
        claude.env,
      );
      const api = (path: string, body?: unknown) =>
        fetch(new URL(`api/${path}`, server!.url), {
          ...(body === undefined
            ? {}
            : {
                method: "POST",
                headers: { "content-type": "application/json" },
                body: JSON.stringify(body),
              }),
        });
      // Feedback as the page sends it: bound to the guide and the source the page shows.
      const bundle = (await (await api("bundle")).json()) as ViewerBundle;
      const request = {
        id: "original",
        elementId,
        kind: "correct",
        note: "Explain the queued job",
        explainer: "demo",
        at: new Date().toISOString(),
        context: artifactIdentity(bundle.explainer, bundle.index),
        outcome: {
          revision: 0,
          status: "pending",
          reason: "Awaiting an explicit revision pass.",
          at: new Date().toISOString(),
        },
      };
      const appendRequest = async (sent: typeof request) => {
        const response = await api("requests", sent);
        expect(response.status).toBe(201);
        expect((await response.json()).contextStatus).toBe("current");
      };
      await appendRequest(request);
      await appendRequest({ ...request, id: "reject-me", note: "Use a different explanation" });
      const problems = watchProblems(page);
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      await page.goto(server.url + "?mode=explore&perspective=explore&view=view:queue");
      const connection = page.getByTestId("connection-status").locator("details");
      await connection.locator("summary").click();
      await expect(connection).toHaveAttribute("open", "");
      await page.getByRole("button", { name: "Jobs", exact: true }).click();
      await expect(connection).not.toHaveAttribute("open", "");
      const panel = page.getByTestId("jobs-panel");
      await panel.getByLabel("Explain the queued job").check();
      await panel.getByLabel("Use a different explanation").check();
      await panel.getByRole("button", { name: "Start selected job" }).click();
      await expect(panel).toContainText("rate limited");
      await panel.getByRole("button", { name: "Retry job" }).click();
      await expect(panel.locator('[data-job-state="running"]')).toContainText(
        "Starting configured Claude Code",
      );
      await appendRequest({ ...request, id: "new-feedback", note: "Keep this feedback for later" });
      release();
      await panel.getByRole("button", { name: "Review proposal" }).click();
      const modal = page.getByRole("dialog", { name: "Review job proposal" });
      await modal.getByText("Source before/after", { exact: true }).click();
      const source = modal.locator(".job-source");
      await expect(source.getByText("Before", { exact: true }).first()).toBeVisible();
      await expect(source.getByText("After", { exact: true }).first()).toBeVisible();
      await modal.getByText("Source before/after", { exact: true }).click();
      const item = modal.getByRole("group", { name: "Explain the queued job", exact: true });
      const summary = item.getByRole("region", { name: "Summary change" });
      await expect(summary.locator(".job-before")).toHaveText("Queue holds pending jobs.");
      await expect(summary.locator(".job-after")).toHaveText(
        "The queue holds pending jobs until the runner takes them.",
      );
      await expect(summary.locator(".job-after mark")).toHaveText([
        "The queue",
        "jobs until the runner takes them.",
      ]);
      await expect(
        item.getByRole("region", { name: "Detail change" }).locator("strong").first(),
      ).toHaveText("queue");
      await expect(item.getByRole("region", { name: "Code links change" })).toContainText(
        "src/queue.ts:28–32 (defined here) · ok",
      );
      await expect(item.getByRole("region", { name: "Code links change" })).toContainText(
        "src/queue.ts:28–36 (defined here) · ok",
      );
      await expect(item.locator(".job-raw-change pre").first()).toBeHidden();
      await item.getByText("Show raw change", { exact: true }).first().click();
      await expect(item.locator(".job-raw-change pre").first()).toContainText('"startLine"');
      await item.getByText("Show raw change", { exact: true }).first().click();
      expect(await modal.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
      await expect(modal.getByRole("button", { name: "Accept reviewed revision" })).toBeDisabled();
      await item.getByLabel("Decision").selectOption("addressed");
      await item.getByLabel("Reason (required)").fill("Checked queue source");
      const reject = modal.getByRole("group", { name: "Use a different explanation", exact: true });
      await reject.getByLabel("Decision").selectOption("rejected");
      await reject.getByLabel("Reason (required)").fill("Keep the original meaning");
      await expect(modal.getByRole("button", { name: "Accept reviewed revision" })).toBeDisabled();
      await modal.getByRole("button", { name: "Review decisions" }).click();
      await expect(modal.getByRole("button", { name: "Accept reviewed revision" })).toBeEnabled();
      // The same review, decided in another view.
      const completed = (await (await api("jobs")).json()).jobs.find(
        (job: { state: string }) => job.state === "completed",
      );
      const reviewed = await api(`jobs/${completed.id}/review`, {
        attemptId: completed.owner.attemptId,
        decisions: [
          { id: "original", status: "addressed", reason: "Checked source in another view" },
          { id: "reject-me", status: "rejected", reason: "Keep the original meaning" },
        ],
      });
      expect(reviewed.status).toBe(200);
      const staleResponse = page.waitForResponse((response) => response.url().endsWith("/accept"));
      await modal.getByRole("button", { name: "Accept reviewed revision" }).click();
      expect((await staleResponse).status()).toBe(409);
      await expect(modal.getByRole("alert")).toContainText(
        "The decisions changed in another view; review again.",
      );
      await expect(item.getByLabel("Reason (required)")).toHaveValue(
        "Checked source in another view",
      );
      await expect(modal.getByRole("button", { name: "Accept reviewed revision" })).toBeDisabled();
      await modal.getByRole("button", { name: "Review decisions" }).click();
      await expect(modal.getByRole("button", { name: "Accept reviewed revision" })).toBeEnabled();
      await modal.getByRole("button", { name: "Accept reviewed revision" }).click();
      await expect(panel).toContainText("Accepted");
      expect(
        (await requestsOf(root, "demo")).map((r) => [r.id, r.outcome.status, r.outcome.revision]),
      ).toEqual([
        ["original", "addressed", 1],
        ["reject-me", "rejected", 1],
        ["new-feedback", "pending", 0],
      ]);
      if (width === 390) await page.getByRole("button", { name: "Jobs", exact: true }).click();
      const author = page.getByTestId("graph-author");
      await author.locator("summary").click();
      await expect(author.getByLabel("Group name")).toBeVisible();
      await page.getByRole("button", { name: "Search and guides" }).click();
      const search = page.getByRole("dialog", { name: "Search and guides" });
      await search.getByRole("searchbox").click({ timeout: 5000 });
      await search.getByRole("searchbox").fill("Queue");
      await expect(search.locator("[data-kind]").first()).toBeVisible();
      await search.getByRole("button", { name: "Close search" }).click();
      await expect(author.getByLabel("Group name")).toBeVisible();
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(
        true,
      );
      await author.locator("summary").click();
      if (width === 390) await page.getByRole("button", { name: "Jobs", exact: true }).click();
      const acceptedBytes = readFileSync(join(root, ".explainer/demo.explainer.json"), "utf8");
      await panel.getByLabel("Keep this feedback for later").check();
      await panel.getByRole("button", { name: "Start selected job" }).click();
      await expect(panel.locator('[data-job-state="running"]')).toContainText(
        "Starting configured Claude Code",
      );
      await panel.getByRole("button", { name: "Cancel job" }).click();
      await expect(panel).toContainText("Canceled");
      await page.reload();
      await page.getByRole("button", { name: "Jobs", exact: true }).click();
      await expect(panel).toContainText("Accepted");
      await expect(panel).toContainText("Canceled");
      expect(readFileSync(join(root, ".explainer/demo.explainer.json"), "utf8")).toBe(
        acceptedBytes,
      );
      expect((await requestsOf(root, "demo")).map((r) => r.outcome.status)).toEqual([
        "addressed",
        "rejected",
        "pending",
      ]);
      expect(problems).toEqual([
        "console.error: Failed to load resource: the server responded with a status of 409 (Conflict)",
      ]);
      expect(claude.calls()).toBe(3);
    } finally {
      release();
      await server?.close();
      for (const dir of [root, skill, claude.dir]) rmSync(dir, { recursive: true, force: true });
    }
  });
