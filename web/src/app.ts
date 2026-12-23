/**
 * Start page of the web UI. It is still empty except for a heading.
 *
 * @relation(ARCH-003, scope=file)
 */

/** Shows the start page in the given element. */
export function renderApp(root: Element): void {
  const heading = document.createElement("h1");
  heading.textContent = "DenLab";
  const note = document.createElement("p");
  note.textContent = "The workbench is not implemented yet.";
  root.replaceChildren(heading, note);
}
