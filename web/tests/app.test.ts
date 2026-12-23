import { expect, test } from "vitest";

import { renderApp } from "../src/app";

test("the start page shows the name", () => {
  const root = document.createElement("main");
  renderApp(root);
  expect(root.querySelector("h1")?.textContent).toBe("DenLab");
});

test("rendering again replaces the content", () => {
  const root = document.createElement("main");
  renderApp(root);
  renderApp(root);
  expect(root.querySelectorAll("h1")).toHaveLength(1);
});
