# Security

> 🇩🇪 Deutsche Fassung: [SECURITY_de.md](SECURITY_de.md)

## Supported versions

Security fixes are provided for the latest version.

## Reporting a vulnerability

Please do not report security vulnerabilities as a public issue. Use GitHub's
private reporting: in the repository under **Security**, the button
[**Report a vulnerability**](https://github.com/the78mole/DenLab/security/advisories/new).

Helpful are the version of DenLab, the operating system and a description of
how to trigger the problem.

DenLab is a spare-time project. An answer comes as soon as possible; there
is no fixed deadline.

## Scope

DenLab is meant to control laboratory and test equipment. So far it only
consists of a scaffold: the core opens no network connections and controls no
hardware. Relevant are mainly:

- problems in the core `denlab-core` or in the web UI,
- problems in the publication (releases, project page, workflows).
