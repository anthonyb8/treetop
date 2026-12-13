// ANB-15. Opening treetop on the phone shows every held tree the way the
// terminal's list does, with what waits on you lifted to the top, and keeps
// showing the last pool, said to be old, while the server is out of reach.
import { expect, test } from "@playwright/test";
import { card, pool, serve, shot } from "./fixtures";

test("the pool shows what needs you first, then each base's trees, then Parked", async ({ page }) => {
  await serve(page, () => pool);
  await page.goto("/");

  const needsYou = page.getByRole("region", { name: "Needs you" });
  await expect(needsYou.getByRole("link", { name: "tree 17" })).toContainText(
    "Fix the login redirect loop",
  );
  await expect(needsYou.getByRole("link", { name: "tree 17" })).toContainText(
    "asks: Which auth provider should the login use, Clerk or Supabase?",
  );
  await expect(needsYou.getByRole("img", { name: "asks you" })).toBeVisible();
  await expect(needsYou).toContainText("#41 ✗ ci");

  const main = page.getByRole("region", { name: "main" });
  const trees = main.getByRole("link");
  await expect(trees).toHaveText([/^\s*14\s*Rate limit the public API\s*$/, /^\s*12\s*Tighten the pricing copy\s*$/]);
  await expect(main.getByRole("img", { name: "working" })).toBeVisible();
  await expect(main).toContainText(":7777");
  await expect(page.getByText("3 free trees")).toBeVisible();
  await expect(page.getByRole("banner")).toContainText(/1\s*needs you\s*2\s*held\s*3\s*free/);
  await shot(page, "test-results/pool.png");

  await expect(page.getByRole("link", { name: "tree 6" })).toHaveCount(0);
  await page.getByRole("button", { name: "Parked · 1" }).click();
  await expect(page.getByRole("link", { name: "tree 6" })).toContainText("Send invoices as PDFs");
  await shot(page, "test-results/pool-parked.png", { fullPage: true });
});

// ANB-170: a card is its tree's row, a mark and the task in words, with a
// second line only while the tree needs you.
test("a tree that asks says its question under its task, and a working one is one line", async ({ page }) => {
  const asking = card("21", {
    mark: "waiting",
    needs_you: true,
    row: { mark: "asks", task: "Keep sessions alive", line: "asks: Extend the cookie TTL, or refresh on a 401?" },
  });
  const working = card("22", { row: { mark: "working", task: "Rate limit the public API", line: null } });
  const failing = card("23", {
    needs_you: true,
    row: { mark: "failed", task: "Retry failed webhooks", line: "failed: test (ubuntu)" },
  });
  const ready = card("24", {
    row: { mark: "ready", task: "Tighten the pricing copy", line: "ready to merge · approved, checks green" },
  });
  await serve(page, () => ({
    ...pool,
    needs_you: [asking, failing],
    groups: [{ base: "main", checkout: null, cards: [working, ready] }],
    parked: [],
  }));
  await page.goto("/");

  const asks = page.getByRole("link", { name: "tree 21" });
  await expect(asks).toContainText("Keep sessions alive");
  await expect(asks.locator("p")).toHaveText(["asks: Extend the cookie TTL, or refresh on a 401?"]);
  const failed = page.getByRole("link", { name: "tree 23" }).locator("p");
  await expect(failed).toHaveText(["failed: test (ubuntu)"]);
  await expect(failed).toHaveCSS("color", "rgb(234, 105, 98)");
  // A card's second line starts under its task, as the terminal's row has it.
  for (const tree of ["21", "23", "24"]) {
    const open = page.getByRole("link", { name: `tree ${tree}` });
    const [task, second] = [await open.locator(".title").boundingBox(), await open.locator("p").boundingBox()];
    expect(Math.abs(second!.x - task!.x), `tree ${tree}`).toBeLessThan(1);
  }
  // A question is answered; a failed check is opened.
  await expect(page.locator(".loud .answer")).toHaveText(["Answer ›", "Open ›"]);
  await expect(page.getByRole("link", { name: "tree 22" }).locator("p")).toHaveCount(0);
  const merge = page.getByRole("link", { name: "tree 24" }).locator("p");
  await expect(merge).toHaveText(["ready to merge · approved, checks green"]);
  await expect(merge).toHaveCSS("color", "rgb(169, 182, 101)");
  await shot(page, "test-results/pool-rows.png");
});

// ANB-170: a long question wraps inside its card, whole, rather than running
// off an iPhone's screen or hiding its choice behind an ellipsis.
test("a long question wraps inside its card", async ({ page }) => {
  const question =
    "asks: The session cookie expires after an hour, so a user mid-checkout is signed out; " +
    "should I extend the cookie TTL to a day, or refresh it on a 401 and retry the request, " +
    "which touches every API call the app makes?";
  const asking = card("21", {
    mark: "waiting",
    needs_you: true,
    says: question.slice("asks: ".length),
    row: { mark: "asks", task: "Keep sessions alive", line: question },
  });
  await serve(page, () => ({ ...pool, needs_you: [asking], groups: [], parked: [] }));
  await page.goto("/");

  const link = page.getByRole("link", { name: "tree 21" });
  const line = link.locator("p");
  await expect(line).toHaveText([question]);
  const [box, inside] = [await line.boundingBox(), await link.boundingBox()];
  expect(box && inside).toBeTruthy();
  expect(box!.x).toBeGreaterThanOrEqual(inside!.x);
  expect(box!.x + box!.width).toBeLessThanOrEqual(inside!.x + inside!.width);
  // 15px at 1.45 is about 22px a line: it wraps, and none of it is cut.
  expect(box!.height).toBeGreaterThan(30);
  expect(await line.evaluate((p) => p.scrollHeight - p.clientHeight)).toBe(0);
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(
    page.viewportSize()!.width,
  );
  await shot(page, "test-results/pool-long-question.png");
});

test("with the server out of reach, the last pool still shows and says so", async ({ page }) => {
  let isDown = false;
  await serve(page, () => (isDown ? "down" : pool));
  await page.goto("/");
  await expect(page.getByRole("link", { name: "tree 17" })).toBeVisible();

  isDown = true;
  await page.reload();
  await expect(page.getByRole("status")).toHaveText(
    "Can't reach the server - showing the pool as it last was.",
  );
  await expect(page.getByRole("link", { name: "tree 17" })).toBeVisible();
  await shot(page, "test-results/pool-offline.png");
});

test("a first open with the server out of reach says so and offers a retry", async ({ page }) => {
  // The screen asks again every few seconds on its own; with the clock held,
  // only the button can bring the pool back.
  await page.clock.install({ time: new Date("2026-11-01T09:00:00Z") });
  await page.clock.pauseAt(new Date("2026-11-01T09:00:01Z"));
  let isDown = true;
  await serve(page, () => (isDown ? "down" : pool));
  await page.goto("/");
  await expect(page.getByText("Can't reach the server.")).toBeVisible();
  await shot(page, "test-results/pool-unreachable.png");

  isDown = false;
  await page.getByRole("button", { name: "Try again" }).click();
  await expect(page.getByRole("link", { name: "tree 17" })).toBeVisible();
});
