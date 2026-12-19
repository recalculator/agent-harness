import { test, expect } from "@playwright/test";

test("adds a note from the page", async ({ page }) => {
  await page.goto("/");
  await page.getByLabel("Note").fill("water the plants");
  await page.getByRole("button", { name: "Add" }).click();
  await expect(page.getByRole("listitem").filter({ hasText: "water the plants" })).toBeVisible();
});
