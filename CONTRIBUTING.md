# Contributing to DenLab

> 🇩🇪 Deutsche Fassung: [CONTRIBUTING_de.md](CONTRIBUTING_de.md)

Thank you for your interest! Bug reports, feature requests and pull requests
are welcome.

## Before you start

- Read the [requirements](https://the78mole.github.io/DenLab/requirements/).
  They describe what DenLab is meant to do. The field `STAGE` shows what
  belongs to the first scope (`Base`) and what deliberately comes later
  (`Later`). Your idea may already be planned there.
- For anything beyond a small fix, open an
  [issue](https://github.com/the78mole/DenLab/issues) or a
  [discussion](https://github.com/the78mole/DenLab/discussions) first. That
  way we agree on the approach before you invest time.
- Keep every pull request to one result that can be checked in one piece.
  Split core, web UI, requirements and infrastructure into a short series of
  pull requests if they do not belong together.
- The primary language of the project is English: requirements,
  documentation, code comments, error messages, commit messages and
  identifiers. The documents also exist in German (`*_de.md`), and the
  requirements carry their German wording in a comment starting with `[DE]`.
  If you change a document, update the German version too or say in the pull
  request that it is missing. Issues and pull requests in German are fine.

## Branches and pull requests

- Branch off the current `main`, not off a release tag.
- If a pull request builds on another one, state the order and open the second
  only after the first is merged. Several pull requests containing the same
  unmerged commits cannot be reviewed individually.
- Pull requests are squash-merged. The pull request title thus becomes the
  commit message on `main`, and the workflow computes the next version from it
  (see [Versions and releases](README.md#versions-and-releases)). The title
  therefore follows Conventional Commits, for example
  `feat: show connected instruments` or
  `fix(core): report a lost connection`. `feat:` bumps the middle
  number, `!:` the first, everything else the last.
- Every merge to `main` goes into a release without any further step. Merges in
  quick succession may end up in one release. `main` must therefore always be
  usable.
- For a pull request from a fork, keep **Allow edits by maintainers** enabled.

## Development environment

You need Rust (stable), Node.js 26 and Python 3.

```sh
cargo test --workspace
(cd web && npm ci && npm test && npm run build)
pip install -r requirements-dev.txt -e drivers/python
cargo build --workspace
pytest tests drivers/python/tests drivers/templates/python
```

`npm run dev` in `web` builds the web UI again after every change. A debug build
of `denlab serve` delivers it from `web/dist` at <http://localhost:7370>; reload
the page to see the change. A release build contains the files, so run
`npm run build` before it.

For working on the requirements:

```sh
pip install -r req/requirements.txt
strictdoc export . --output-dir output
```

The [README](README.md) describes the layout of the repository.

## Architecture rules for changes

- **The core is a program of its own.** It runs close to the device under test
  and the instruments.
- **Rust where performance is decisive, Python where many user contributions
  are expected.** The core is written in Rust. Which parts will be written in
  Python is still being worked out in the requirements.
- **The user interface runs in the browser.** It is written in
  TypeScript with React. The graphical editor will use
  [React Flow](https://reactflow.dev/) (`@xyflow/react`).
- **Logic without UI stays without UI.** Everything that can be tested without
  a browser window lives outside the views.

## Requirements

The requirements are StrictDoc documents in [`req/sdoc`](req/sdoc);
[`req/README.md`](req/README.md) describes structure, export and editing in
the browser.

- Name the UIDs of the requirements the pull request implements or touches
  (for example `ARCH-005`, `DEL-010`).
- **Update the `STATUS` of the affected requirements in the same pull
  request.** Otherwise the
  [statistics](https://the78mole.github.io/DenLab/requirements/choice_statistics.html)
  show a state that does not match the code.
  - `Implemented`: after the merge, the code on `main` fulfils the whole
    statement. If only part is fulfilled, the requirement stays `Agreed`, and
    the pull request names what is missing.
  - `Verified`: an automated test in the repository proves the statement.
    Name the test in the pull request.
  - If a change no longer fulfils a requirement, the status goes back to
    `Agreed`.
- **Link code and tests to the requirements** with a StrictDoc `@relation`
  marker in a comment. A UID only in the prose of a comment is not enough:
  only the marker makes the location appear at the requirement in the export
  (row `RELATIONS (File)`) and vice versa.
  - TypeScript: whole file only, in the header comment.
  - Function, method, test, in Rust also struct, field and variant: in the doc
    comment (`///`) or docstring
    `@relation(ARCH-001, ARCH-002, scope=function)`.
  - Python class: in the docstring `@relation(DEL-012, scope=class)`.
  - Whole file: in the header comment (`//!`) or the module docstring
    `@relation(ARCH-001, scope=file)`.
  - Single constant or attribute in Python: as the last comment line before it
    `# @relation(DEL-011, scope=line)`. The line starts with `# `, not with
    `#:`, otherwise StrictDoc does not recognise the marker.
  - `scope=line` only applies to the one line after the marker. If several
    lines belong to it (multi-line value, several constants or methods),
    enclose them with `# @relation(DEL-013, scope=range_start)` before and
    `# @relation(DEL-013, scope=range_end)` after.
  - Several UIDs go into one marker, separated by comma and space. Write out
    ranges such as "DEL-010 to DEL-013".
  - A test references the requirement it proves.
- Behaviour not covered by a requirement needs a requirement first. New
  requirements start with the status `Proposed`. If you are unsure which
  document it belongs to, use `03_proposals.sdoc`. Write it in English and,
  if you can, add the German wording in a comment starting with `[DE]`.
- Do not change the statement of an agreed requirement in passing. Propose
  the new wording in the pull request and give reasons.
- After changes to the requirements or the markers, run `strictdoc format .`
  and `strictdoc export . --output-dir output`. The export aborts on unknown
  UIDs, including those in an `@relation` marker.

## Pull request checklist

These are the commands the workflow runs as well. If they pass locally, the
workflow should be green:

- `cargo test --workspace --locked` passes
- in `web`: `npm ci`, `npm test` and `npm run build` pass
- `pytest tests drivers/python/tests drivers/templates/python` passes
- for changes to the requirements or to `@relation` markers:
  `strictdoc export . --output-dir output`

The workflow does not check these yet, but they are expected anyway:

- `cargo fmt --all -- --check` is clean
- `cargo clippy --workspace --locked --all-targets -- -D warnings` is clean

For changes to the dependencies: `python tools/check_licenses.py` passes. It
needs the packages of `requirements-dev.txt`, `req/requirements.txt` and
`drivers/python`.

Also:

- New behaviour and new error cases have tests.
- README.md and README_de.md are updated if the behaviour for users changes.
- The diff only contains the work of this pull request: no build output
  (`target/`, `web/dist/`, `output/`), no personal settings, no unrelated cleanup.
- Do not change the version number by hand. It is set at build time.

First pull request from a fork? The workflow may then wait for approval. That
is a GitHub setting for new contributors and not a mistake on your side.

## License of contributions

DenLab is licensed under the [MIT License](LICENSE), and contributions are
licensed under it as well ("inbound = outbound"). There is no contributor
license agreement (CLA). You keep the copyright of your contribution.

By contributing you confirm that you may submit it under the MIT License. Do
not take code from a source whose license is incompatible with the MIT
License (for example GPL). Re-creating the behaviour of another tool is fine;
translating or copying its code is not.

The same applies to dependencies. `tools/check_licenses.py` lists the allowed
licenses, and the workflow fails for any other. Components of DenLab need a
license without conditions for the code of DenLab, such as MIT, Apache-2.0 or
BSD. Tools that only build or test DenLab may also be under the MPL-2.0. To
allow another license, add it there and give the reason in the pull request.

## Security vulnerabilities

Do not report security vulnerabilities as a public issue, but as described in
[SECURITY.md](SECURITY.md).
