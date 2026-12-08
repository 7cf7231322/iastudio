# Security Policy

## Supported Versions

Versions of **Studio IA** (`equipe-ia-studio`) currently supported with security updates:

| Version | Supported |
| ------- | --------- |
| 5.1.x   | :white_check_mark: |
| 5.0.x   | :x: |
| 4.0.x   | :white_check_mark: |
| < 4.0   | :x: |

## Reporting a Vulnerability

Please do not open a public issue for security vulnerabilities (such as credential/token exposure, SSH/remote host handling flaws, path traversal, or command/script execution risks).

* **How to report:** Send a detailed report privately to the project maintainers with reproduction steps, affected version or commit, and potential impact.
* **Response target:** Acknowledgment within 72 hours, followed by a remediation plan or fix once verified.

## Security Practices for Studio IA

* **Secrets & API keys:** Never commit API keys, tokens, passwords, or private SSH keys to the repository. Prefer environment variables or secure local storage.
* **On-demand downloads & Rea:** Only download models, CLI tools, or external components (including **Rea**) from trusted sources and verify checksums or release integrity when available.
* **Remote host & server setup:** Review target host parameters, SSH keys, and server setup commands before running installation or remote actions on production infrastructure.
