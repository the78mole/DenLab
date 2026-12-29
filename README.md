# DenLab

> 🇩🇪 Deutsche Fassung: [README_de.md](README_de.md)

[![Build](https://github.com/the78mole/DenLab/actions/workflows/build.yml/badge.svg?branch=main)](https://github.com/the78mole/DenLab/actions/workflows/build.yml)
[![Release](https://img.shields.io/github/v/release/the78mole/DenLab?label=release)](https://github.com/the78mole/DenLab/releases/latest)
[![GitHub Pages](https://img.shields.io/github/deployments/the78mole/DenLab/github-pages?label=pages)](https://the78mole.github.io/DenLab/)
[![License: MIT](https://img.shields.io/github/license/the78mole/DenLab)](LICENSE)
[![Renovate](https://img.shields.io/badge/renovate-enabled-brightgreen.svg)](https://renovatebot.com)

Modular lab workbench to visually model test setups, control instruments
manually via CLI or web UI, and automate tests. The core runs on hardware
close to the device under test (DUT) and the instruments, the user interface
runs in the browser.

**Status:** In development. The service, the command line and a simple web UI
operate a simulated power supply, see [Command line and service](docs/cli.md).
There are [drivers](drivers/python/README.md) for the FNIRSI DPS-150 and, not
tested with a real instrument yet, for the EA-PS 2084-10B, and one for the
oscilloscope [Hantek 6254BC](drivers/hantek-6254bc/README.md). What DenLab is meant
to do is described in the
[requirements](https://the78mole.github.io/DenLab/requirements/).

## Layout

| Path | Content |
| --- | --- |
| [`core`](core) | Program `denlab` in Rust: service, command line and simulated power supply |
| [`proto`](proto) | Messages between the service and the drivers, see [Driver protocol](docs/driver-protocol.md) |
| [`drivers/python`](drivers/python) | Drivers in Python |
| [`drivers/hantek-6254bc`](drivers/hantek-6254bc/README.md) | Driver for the oscilloscope Hantek 6254BC in Rust |
| [`drivers/templates`](drivers/templates/README.md) | Templates for your own driver in Python or Rust |
| [`schema`](schema) | JSON Schemas of the setup file and the test file |
| [`examples`](examples) | Example of a setup |
| [`web`](web) | Web UI in TypeScript with React, built with Vite |
| [`tools/build_site.py`](tools/build_site.py) | Builds the overview page for GitHub Pages |
| [`tools/check_licenses.py`](tools/check_licenses.py) | Checks the licenses of all dependencies |
| [`tools/third_party_licenses.py`](tools/third_party_licenses.py) | Collects the license texts for the release |
| [`req`](req) | Requirements as StrictDoc documents |
| [`tests`](tests) | Python tests for the tools |

## Building locally

You need Rust (stable), Node.js 26 and Python 3.

```sh
# Core
cargo test --workspace
cargo run -- --setup examples/simulated.yaml status
cargo run -- stop

# Web UI
cd web
npm ci
npm test
npm run build
cd ..
cargo run -- --setup examples/simulated.yaml serve  # http://localhost:7370

# Tools and drivers in Python
pip install -r requirements-dev.txt -e drivers/python
cargo build --workspace
pytest tests drivers/python/tests drivers/templates/python
```

## Versions and releases

Every push to `main` results in a new version. The workflow
[`Build`](.github/workflows/build.yml) computes it with
[`paulhatch/semantic-version`](https://github.com/PaulHatch/semantic-version)
from the commit messages since the last tag:

| Commit message | Effect | Example |
| --- | --- | --- |
| contains `!:` or `BREAKING CHANGE:` | first number | 1.4.2 becomes 2.0.0 |
| contains `feat:` or `feat(scope):` | middle number | 1.4.2 becomes 1.5.0 |
| anything else | last number | 1.4.2 becomes 1.4.3 |

The workflow sets the tag `v<version>`, creates a release and republishes
GitHub Pages:

- **Release:** `denlab-<version>-<platform>` for Linux (x86_64,
  aarch64), Windows (x86_64) and macOS (Intel and Apple Silicon), and
  `DenLab-Requirements-v<version>.html` (requirements in one file). Every
  archive also contains the license texts of the components.
- **GitHub Pages:** the [overview page](https://the78mole.github.io/DenLab/)
  with requirements, test report and coverage.

For a pull request the workflow builds everything but publishes nothing. The
overview page is attached to the run as artifact `site`.

### Overview page

The start page on GitHub Pages shows key figures on tiles: implementation
status of the requirements, link to the code, tests and test coverage for
Rust, the web UI and Python. Every tile leads to the details. The key figures
are also available in `/metrics.json`.

## Requirements

The requirements are StrictDoc documents in [`req/sdoc`](req/sdoc).
[`req/README.md`](req/README.md) describes the export and editing in the
browser. The current state of `main` is published at
<https://the78mole.github.io/DenLab/requirements/>.

## Contributing

Bug reports, feature requests and pull requests are welcome.
[CONTRIBUTING.md](CONTRIBUTING.md) describes the workflow, the development
environment and the checklist for pull requests. Please report security
vulnerabilities as described in [SECURITY.md](SECURITY.md).

## License

DenLab is licensed under the [MIT License](LICENSE).
