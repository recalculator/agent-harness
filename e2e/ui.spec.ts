import { expect, test } from "@playwright/test";

test.beforeEach(async ({ page }) => {
  await page.goto("/?preview");
});

test("preview is clearly labeled as sample data", async ({ page }) => {
  await expect(page.getByText("Development preview: sample data only. No models or agents are running.")).toBeVisible();
});

test("dashboard shows exactly three rooms with an obvious empty slot", async ({ page }) => {
  await expect(page.locator("[data-testid^=room-card-]")).toHaveCount(2);
  await expect(page.getByTestId("room-0")).toBeVisible();
  await expect(page.getByTestId("room-1")).toBeVisible();
  await expect(page.getByTestId("room-2")).toBeVisible();
  await expect(page.getByTestId("room-3")).toHaveCount(0);
  await expect(page.getByText("Empty room")).toBeVisible();
  await expect(page.getByText("1/3 passed")).toBeVisible();
});

test("empty room opens folder setup and creates a project", async ({ page }) => {
  await page.getByTestId("room-2").click();
  await expect(page.getByRole("dialog", { name: "Set up slot 3" })).toBeVisible();
  await page.getByTestId("pick-folder").click();
  await expect(page.getByLabel("Project folder")).toHaveValue("/Users/you/Projects/new-idea");
  await page.getByLabel("Project name").fill("New Idea");
  await page.getByRole("button", { name: "Create project" }).click();
  await expect(page.getByRole("heading", { name: "New Idea" })).toBeVisible();
  await expect(page.getByText("Talk to your lead")).toBeVisible();
});

test("workspace: chat, PRD and tasks are visible; agent roles labeled local vs cloud", async ({ page }) => {
  await page.getByTestId("room-0").click();
  await expect(page.getByRole("heading", { name: "Reading List" })).toBeVisible();
  await expect(page.getByText("Local · Qwen")).toBeVisible();
  await expect(page.getByText("Cloud · Claude Code").first()).toBeVisible();
  await expect(page.getByTestId("task-T2")).toContainText("Building");
  await page.getByRole("tab", { name: "PRD" }).click();
  await expect(page.getByText("Track books I want to read.")).toBeVisible();
  await page.getByTestId("edit-prd").click();
  await expect(page.getByLabel("PRD markdown")).toBeVisible();
});

test("sending a message without a model shows a clear problem, no fake reply", async ({ page }) => {
  await page.getByTestId("room-1").click();
  await page.getByTestId("composer").fill("I want a recipe box app");
  await page.getByTestId("send").click();
  await expect(page.getByText("I want a recipe box app")).toBeVisible();
  await expect(page.getByText(/no local model is connected/)).toBeVisible();
});

test("HTML in chat text is never rendered as markup", async ({ page }) => {
  await page.getByTestId("room-1").click();
  await page.getByTestId("composer").fill("<img src=x onerror=alert(1)> **bold**");
  await page.getByTestId("send").click();
  await expect(page.locator(".chat img")).toHaveCount(0);
});

test("settings show model choice and what runs locally vs in the cloud", async ({ page }) => {
  await page.getByRole("button", { name: "Settings" }).click();
  await expect(page.getByTestId("model-select")).toHaveValue("qwen3:8b");
  await expect(page.getByText("What runs where")).toBeVisible();
  await expect(page.getByText(/builder and tester requests go to Claude/)).toBeVisible();
});

test("a failed reply offers Retry and keeps the user's message (preview UI logic only)", async ({ page }) => {
  await page.getByTestId("room-1").click();
  await page.getByTestId("composer").fill("Hello there");
  await page.getByTestId("send").click();
  await expect(page.getByText("Hello there")).toBeVisible();
  await expect(page.getByTestId("retry-reply")).toBeVisible();
  await page.getByTestId("retry-reply").click();
  await expect(page.getByText(/no local model is connected/).first()).toBeVisible();
  await expect(page.locator(".msg-user")).toHaveCount(1);
});

test("files: chips on sent messages, Files tab statuses, removal (preview UI logic only)", async ({ page }) => {
  await page.getByTestId("room-0").click();
  const chips = page.getByTestId("message-attachments").getByTestId("attachment-chip");
  await expect(chips).toHaveCount(2);
  await expect(chips.first()).toContainText("reading-list-spec.docx");
  await expect(page.locator("[data-status=needs_ocr]")).toContainText("Needs OCR");
  await page.getByRole("tab", { name: /Files/ }).click();
  const rows = page.getByTestId("file-row");
  await expect(rows).toHaveCount(2);
  await expect(page.getByText("your original is never changed or deleted")).toBeVisible();
  const docx = page.locator("[data-testid=file-row][data-name='reading-list-spec.docx']");
  await expect(docx).toContainText("Lead read it in full");
  await expect(docx).toContainText("T2");
  await docx.getByTestId("file-remove").click();
  await expect(docx).toHaveAttribute("data-active", "no");
  await docx.getByTestId("file-restore").click();
  await expect(docx).toHaveAttribute("data-active", "yes");
});

test("attaching in the browser preview is refused honestly (preview UI logic only)", async ({ page }) => {
  await page.getByTestId("room-1").click();
  await page.getByTestId("attach").click();
  await expect(page.getByText(/files can't be read in the browser preview/).first()).toBeVisible();
  await expect(page.getByTestId("pending-attachments")).toHaveCount(0);
});
