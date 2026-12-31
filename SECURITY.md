# Security

Found a hole? Please [report it privately](https://github.com/vikas1337/brimful/security/advisories/new) and not in a public issue. Say what you did, what happened, and which version you used. Fixes go into the newest version only.

## What Brimful protects

- Only paired devices can see or send anything. A phone pairs with the code or the six digits on the PC, and each code works once.
- Names of files and folders can't lead out of the folder for received files.
- Received files are marked as coming from another computer, so Windows and macOS check programs before running them.

## What it doesn't

- Traffic is plain HTTP unless you switch to the private page. Someone who can listen in on your network could read along. This is known and described in the README.
- The private page uses a certificate that your PC makes itself, so browsers warn about it once.
- `brimful.exe` isn't signed, and the Mac app isn't notarized by Apple.
