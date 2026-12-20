# Security policy

## Supported versions

Security fixes are applied to the current supported release. Upgrade notes
are published with releases. Older versions may not receive security fixes.

## Reporting a vulnerability

Please do not report exploitable vulnerabilities in public issues. Use
GitHub's private vulnerability reporting for this repository. If private
reporting is unavailable, contact the repository owner through GitHub and
include a way to reproduce the issue.

Do not include real user data, API tokens, or production database files in a
report. We will acknowledge reports when practical, assess impact, and
coordinate a fix and disclosure with the reporter.

## Deployment notes

The bundled HTTP server does not terminate TLS. Production deployments should
use a TLS reverse proxy, restrict network access, protect bootstrap tokens,
and keep backups separate from the primary data volume. See the server
installation and backup guides for details.
