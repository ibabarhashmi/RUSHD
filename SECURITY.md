# Security Policy

## Reporting a vulnerability

Do not open a public issue for a security problem. Use GitHub's private
vulnerability reporting for this repository (Security → Advisories → Report a
vulnerability). If that channel is unavailable, contact the maintainer through
their GitHub profile and include "security" in the subject.

Please include:

- the affected command or route;
- the exact steps or payload;
- what you expected and what happened;
- the version or commit you tested.

You will get an acknowledgement, a reproduction, and a fix or a written
decision. Credit is given in the release notes unless you ask otherwise.

## Threat model

Rushd is a personal agent kernel. It assumes:

- the operator owns the machine and the `RUSHD_HOME` directory;
- model output is **untrusted** and may be adversarial;
- trigger text and fetched pages are **untrusted** and may contain prompt
  injection;
- the local HTTP door is not exposed to the public internet.

## What the kernel does about it

- **Secrets never enter a worker prompt.** API keys are read from the
  environment at call time, not stored in the transcript.
- **Shell is off by default.** `ALLOW_BASH` is an explicit opt-in. When on, the
  shell runs with a cleared environment, a scratch directory, a timeout and an
  output cap.
- **Egress is deny-by-default for internal addresses.** Loopback, private,
  link-local, CGNAT, unique-local IPv6 and cloud metadata hosts are refused,
  including numeric and userinfo URL forms that `curl` would read differently.
- **The HTTP door is closed by default.** Every route except `/health` needs
  the shared secret. The server derives the source and actor, so a request
  cannot claim to be the CLI or an allowed sender.
- **Files are bounded.** The worker cannot read or write outside its ticket
  directory, and every read, write and shell run has a size and time cap.
- **State is restricted.** The store, token and work directories are created
  with owner-only permissions.

## Supported versions

The current `0.1.x` line receives security fixes. Older commits are not
patched; report against the latest `main`.
