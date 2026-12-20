# Security

Telehand handles everything typed while it controls a device, so reports are taken seriously.

## Reporting a problem

Please don't open a public issue. Use **Security > Report a vulnerability** on the repository's GitHub page, and include
the version and the steps to reproduce it. Only the latest version gets fixes.

## What Telehand does with your input

- The mouse and keyboard hooks exist only while a device is being controlled.
- Input goes only to the paired device, over an encrypted Bluetooth link. What you type or copy is never logged.
- It makes no internet connections and collects no data.
- *Receive copied text* is off by default. When on, Telehand listens on the local network for text sent to an address
  containing a secret key. That text isn't encrypted on the way, so use it only on networks you trust.
- It doesn't need administrator rights.
