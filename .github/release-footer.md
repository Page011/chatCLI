
---

**Which file.** `chatcli-v<version>-x86_64-pc-windows-msvc.exe` is the terminal app, `chatcli-gui-v<version>-x86_64-pc-windows-msvc.exe` is the window app. Download one or both: each runs on its own, and they share your sign-ins and messages (one runs at a time). The `.zip` holds both (winget and Scoop install from it).

**Verify the download.** In `cmd`, in the folder with the file, run `certutil -hashfile <file name> SHA256` and compare it with that file's `.sha256` on this release.

**WhatsApp risk.** WhatsApp support is unofficial: WhatsApp's terms forbid unofficial clients and it can suspend an account that uses one. Use it for personal, low-volume chatting only. You accept this risk.
