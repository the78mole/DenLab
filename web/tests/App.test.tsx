import { render, screen } from "@testing-library/react";
import { expect, test } from "vitest";

import { App } from "../src/App";

test("the start page shows the name", () => {
  render(<App />);
  expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("DenLab");
});
