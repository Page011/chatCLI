# Changelog

All notable changes to this project are documented here.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- A chatcli logo and icon: the Windows exes (`chatcli.exe`, `chatcli-gui.exe`) carry it, the window and its taskbar button use it (the small sizes show two slanted bars), and the logo is above "Pick a chat" when no chat is open, on Settings > About and in the README.
- Window app: the terminal app's keys, including your `[keys]` bindings. The chat list takes the keyboard: `j` and `k` (or the arrows) move through it and show each chat without opening it for good (it counts as read after 2 s, as in the terminal), `g` and `G` go to the first and last chat, `n` and `N` to the next and previous unread chat, Enter (or `l`) opens the chat with its newest message selected, `i` goes to its message box, `R`, `p`, `m` and `z` mark read, pin, mute and hide, and Esc closes the chat. In a selected message `j`, `k`, `g`, `G`, `r`, `e`, `c`, `x`/`d`/Delete, `y`, `o` and `u` work as in the terminal, `i` goes to the message box and Esc (or `h`) back to the chat list. Esc in the message box drops a reply or edit, then selects the newest message. Tab and Shift+Tab switch networks, `:` opens the quick switcher and `?` the Keys page, which now lists the keys from the keymap. A key binding the keymap refuses shows as a notice. The keymap moved to `chatcli-client` so both apps read one copy.
- Message selection: Delete deletes your selected message (after the question), as `x` and `d` do.
- Window app: a bubble layout, Settings > Layout > Message layout (`[gui] message_layout = "list" | "bubbles"`). Your messages sit on the right and the others' on the left, each in a block at most 70% of the pane wide (never over 560 px), so you see who wrote what at a glance. In a group the first message of someone else's run shows the avatar and the name above the bubble, a one-to-one chat shows neither. The time is inside every bubble with a check for the send state (the words stay in the screen-reader label), reactions hang under the bubble, a reply shows its quote as a card at the top (a click goes to the quoted message when it is loaded), pictures run edge to edge, and the hover toolbar sits at the bubble's outer top corner. Both layouts stay.
- Window app: each network's button in the left column shows the network's own logo (WhatsApp, Teams) in white on its colour instead of its initials.
- Window app: a thin network column. The button at the bottom of the column (or Settings > Layout > Network column) shrinks it to a 16 px strip with one upright bar per network (the open one full, the others dimmed, a dot under a bar with unread messages or a problem); a bar switches network and the arrow at the bottom brings the column back (`[gui] networks = "full" | "thin"`).
- Window app: the chat list is resized by dragging its right edge (220 to 480 px). Dragged narrower it shows only the avatars with their unread counts, and dragged right to the edge it hides (the same edge brings it back, a double click resets it to 280 px). The width is kept in `[gui] chat_list_width` (0 hidden, 72 avatars, 220 to 480 full, 280 by default).

### Changed

- Releases have each app on its own: `chatcli-v<version>-x86_64-pc-windows-msvc.exe` (terminal) and `chatcli-gui-v<version>-x86_64-pc-windows-msvc.exe` (window), each with its `.sha256`, so you download only the one you want. The zip with both stays for winget and Scoop.

### Fixed

- Window app: Ctrl+V in the message box could close the app on Windows with no error. The check for a copied picture read the clipboard on a second thread while the box pasted the text, and the clipboard hook Windows loads into the process (`wtdccm.dll`) corrupted the heap when the two reads overlapped. The clipboard is now read on the window's thread only, and the run of the window app checks it.
- Window app: the mouse wheel did not scroll a conversation whose messages differ in height: the list jumped straight back to the newest message. Rows coming into view change the list's height in the same frame as the wheel, and that was taken for a layout change rather than the reader scrolling. Whether the list follows the newest message is now decided only when the reader moves it.
- Window app: a second click on the same reply quote, after scrolling away, goes to the quoted message again; a quote of a deleted message says "That message was deleted." instead of "not loaded". A long list of keys on the Keys page wraps inside its box instead of squeezing out the words beside it.

## [0.2.0] - 2026-12-07

### Added

- Window app: motion. Hover and press fade, popups, menus and dialogs fade in with a small rise, the members panel slides in, the message toolbar fades on hover, the reply bar and file cards grow in, the chosen option of a setting slides, a new message fades in (a history load never does), and a jump to a message or to the present scrolls when it is short. Quick (100 to 150 ms), never on navigation, and nothing runs while the window is at rest. New `[gui] motion = "system" | "on" | "off"` (Settings > Appearance): `system` follows Windows "Animation effects"; `off` makes every animation instant. The mouse wheel's own smoothing is Slint's and follows the Windows setting only.
- Window app: the newest message is no longer partly hidden under the message box. Opening the reply or edit bar, the path box or file cards, or a longer draft keeps it in view, and it keeps a little room above the box. The hover toolbar of a message at the top or bottom edge of the list stays inside the list. Long titles, names, addresses and reaction rows no longer push the conversation wider than the window, settings rows stack under their words in a narrow window, and the quick switcher, search and emoji picker scroll inside a box that fits the window. A layout check (`crates/gui/tests/layout.rs`) holds every scene to this at the smallest window, 1280x800 and 1920x1080, at scale 1 and 1.5.
- Window app: Settings > Teams > Live updates sets up the relay from the window: a status line (NOT SET UP, URL SAVED - secrets missing, READY - restart to go live, LIVE, NOT LIVE and why), the steps with Copy buttons for each command, Make secrets (shows the two values once, with their `wrangler secret put` commands; refuses to replace working secrets) and Make new secrets (after a question), Check (the relay checks of `chatcli doctor`), and Restart now, which stops the session cleanly and starts the window again, waiting for the instance lock. `--demo` runs the whole flow on fake values and writes nothing.
- Window app `chatcli-gui`: the terminal app's accounts, store, settings and read rules in a desktop window (network rail, chat list, conversation). It shares `chatcli.lock` with the terminal app, so only one of them runs at a time; `--demo` runs it on sample data. Sign in from the window (Teams in the browser, WhatsApp by QR code), Enter sends and Shift+Enter starts a new line, older messages load as you scroll up, and desktop notifications follow the terminal's rules. A chat counts as read only while the window has focus, is not minimised and shows that chat.
- Window app: message actions with a hover toolbar and keys (Up selects the newest message; `R` reply with a quote, `E` react, `C` edit, `X` delete after a question), clickable reaction chips, an emoji picker (recents, the common set, search), a chat menu (right-click or "more": pin, mute, hide, mark as read), a Ctrl+K quick switcher over both networks with commands, and real settings pages (Appearance with theme and corner radius, Layout, Notifications, Media, Teams setup, WhatsApp privacy, Keys, About) saved to `settings.toml` and `config.json`. A new `[gui]` section holds `theme` and `radius`; the terminal app ignores it.
- Window app: files and pictures. Drag files from the file manager onto the window (an overlay says where they go, or why they cannot), pick them with the + button or Ctrl+O (the system's file dialog on Windows, a one-line path box elsewhere), or paste a copied picture with Ctrl+V or Shift+Insert; each file is a card in the message box with a red reason when it cannot go (`TOO BIG - max 16 MB`, `NOT A FILE - folders cannot be sent`, Teams file sending off) and an x to remove it. Enter sends one message per file, the text as the first file's caption, with `Uploading 45%` on each. Pictures in messages show as thumbnails (WhatsApp pictures of the newest 20 messages load by themselves under the terminal's rules; any picture loads on a click, and a click on a loaded one opens it); files download and open on a click, executables are refused, and a failed download says why, with `Open in browser` where the file has a web address. Profile photos replace the initials where the network has them (`[layout] photos`). A message's "more" button (and `Y`) copies its text or its links.
- Window app: a members button in a group's header opens a panel of its members (asked for once per chat per run, the stored copy shown at once, avatars, a count, loading and error lines; the choice stays as you change chats), `@` in a group lists members to mention and `:` plus two letters lists emoji (Up and Down, Tab or Enter picks, Esc closes; a mention whose name you edit afterwards is sent as plain text), an emoji button and Ctrl+E insert an emoji at the cursor, and Ctrl+F searches every saved message of both networks (the matched words in bold, newest first, typo-tolerant, run off the window thread): Enter or a click opens the chat on its network and selects the message, reading it from the store with the messages around it when it is not loaded, and a row after that window loads the newer messages a page at a time.
- The window app counts the chat as not seen while Windows is locked or a Remote Desktop session is disconnected, and asks before opening a link, naming the host it really goes to.
- Mouse: click a message, a link (asks y/n with the host), an attachment chip, a chat row (a second click opens it), the message box text, a completion item, a footer key hint (not send or quit), the y or n of a question, and items in the command bar, search, settings and the attach prompt; the wheel scrolls them. Pointer moves do nothing.
- `settings.toml`: one hand-edited file for key bindings, theme, layout, notifications, media limits, optional Teams scopes and WhatsApp privacy options. A broken section falls back to its defaults with one notice naming the line and key. `chatcli settings path` and `chatcli settings check`.
- Keys are named actions in a keymap. Rebind them in `settings.toml` (`[keys.<context>]`), with a notice for every mistake and a suggested name. `?` opens a help screen generated from the active keys.
- Message selection (`Enter` on a chat, or `Esc` from the message box): reply with a quote, react, edit and delete your own messages, open links, open attachments.
- Replies with a quote on Teams and WhatsApp. Teams needs the new `ChatMessage.Send` permission: log out of Teams and sign in again after upgrading.
- Reactions on Teams and WhatsApp, shown as counts under each message, with an emoji picker (`Ctrl+E`, Recent first) and `:shortcode` completion.
- Edit and delete your own messages on Teams and WhatsApp. Edits and deletes from other people update in place.
- `@mention` completion in group chats on both networks. Chats where you were mentioned show `@` after the unread count.
- `[keys.common]`: bind a key once for every context its action applies to. The movement, accept and back keys are one action each wherever they work (`up`, `down`, `top`, `bottom`, `page_up`, `page_down`, `accept`, `back`), so one binding moves through the chat list, a message selection, a popup and help alike. The editing keys (cursor, word jumps, `Ctrl+W`, `Ctrl+Backspace`, `Delete`, `Ctrl+U`, `Home`, `End`) work in every box you type in: the chat filter, the command bar, search, the emoji search and the file prompt.
- Message box editing: cursor movement, word jumps, whole-emoji delete, multi-line drafts (`Shift+Enter`, `Ctrl+J`, `Alt+Enter`), safe paste that never sends, and a length check before sending. Shift+Enter works on Unix terminals that offer the kitty keyboard protocol: chatcli turns it on at start and off at exit.
- Media: attachments show as chips; `o` downloads on demand into a capped cache and opens the file in the default app; `v` shows image thumbnails with half-block characters, or Sixel, Kitty or iTerm2 graphics where the terminal supports them. `chatcli media clear`.
- Send pictures and files on both networks: `Ctrl+O` path prompt with Tab completion, dropped paths, and clipboard pictures (`Alt+V`). Pictures are re-encoded, which drops EXIF data. Teams files go through your OneDrive and need the optional `files_write` setting.
- Optional Teams file downloads (`[teams] files_read`).
- Open links from messages in the browser (`u` in message selection), after an `Open <host>? y/n` line that shows the real host.
- Colour themes with named roles (`[theme]`, `high-contrast`, `light`, `dark`) and `NO_COLOR` support.
- Layout options: sidebar width, 12-hour time, date order, compact rows, hidden previews.
- Desktop notifications for new messages: a toast on Windows, a freedesktop notification on Linux (any notification daemon: dunst, mako, GNOME, KDE). A choice of how much text shows (`[notifications] preview`), folded per chat.
- Scroll past the top to load older messages on Teams (one page per scroll) and WhatsApp (asks your phone).
- `n` and `N` jump to the next and previous unread chat; `R` marks the chat read, and `:readall` every chat after a y/n.
- Pin, mute and hide chats (`p`, `m`, `z`, `Z`). WhatsApp syncs them with the phone.
- WhatsApp message status in a column left of your messages (#71): `✓` on your newest message the other person has read (in a group, everyone has), then `●` on each later one that reached their phone and `○` on each that has not yet. A message still sending (Teams too) shows `◷` there instead of `[sending]`. The marks can be changed in Settings, Appearance (`[theme] mark_sending`, `mark_sent`, `mark_delivered`, `mark_read`). Not in your chat with yourself. Teams cannot show this: Microsoft Graph does not say what other people have read.
- Local full-text search across both networks (`Ctrl+F`, `chatcli search <text>`).
- Search the open chat: `/` in message selection (or `:searchchat`) opens the search box over that chat only, and `Enter` selects the message found; `Ctrl+O` comes back. Rebind it as `search_chat` (#78).
- `n` and `N` in message selection select the next older and newer message in the open chat that the last search (`/` or `Ctrl+F`) matches, past the hits the box listed. `Ctrl+O` comes back. Rebind them as `next_match` and `prev_match`.
- `Enter` on a reply in message selection selects the message it quotes, reading it from the local store when it is far back; `Ctrl+O` comes back. Rebind it as `jump_to_quoted`.
- Search forgives typos: when nothing matches as typed, the nearest stored words are searched instead (`budjet` finds "budget"), and the box says so. `chatcli search` does the same.
- WhatsApp typing indicator, and your own typing (on by default; `[whatsapp] send_typing = false` turns it off).
- WhatsApp pictures download by themselves when you open a chat (or a new one arrives in it): thumbnails show under the message as with `v`. `[whatsapp] download_images = false` turns it off.
- `chatcli doctor [--online] [--json]` checks the setup and prints fixes.
- `chatcli relay url <url>` and `chatcli relay setup <url> --rotate`.
- `chatcli --help`.
- `--demo` shows every feature above on fake data, with its media in a temporary folder.
- Portability groundwork for Linux and macOS: data folder, file lock, browser launch, keychains, best-effort CI jobs.
- Linux: `CHATCLI_SECRET_STORE=file` keeps secrets in `secrets.json` in the data folder (mode 0600, not encrypted) for systems with no Secret Service.
- Winget and Scoop manifests (not yet submitted), a code-signing write-up, a memory benchmark script, a relay end-to-end test, WhatsApp fake-transport tests, and release notes built from this file.
- Sidebar preview: moving through the chat list (arrow keys, j/k, page keys, a click) shows each chat in the message pane at once. Enter replies, Esc goes back. A previewed chat counts as read after 2 s on screen, never while its pane is hidden.
- `:` command bar (everywhere outside the boxes you type in): lists every command and your chats. Commands also work as `:command` at the start of the message box, from one list with the emoji shortcodes: `:help` `:settings` `:keys` `:theme` `:layout` `:notifications` `:search` `:searchchat` `:refresh` `:readall` `:signin` `:signout` `:about` `:tour` `:quit`.
- Settings screen (`F2`, `:settings`): theme and the 14 colour roles with a live preview, layout, notifications, media limits, Teams file permissions and WhatsApp privacy options. Every change applies at once and is saved to `settings.toml`, one key at a time, with comments kept. A `settings.toml` that does not parse is never written: the change applies for the session and `NOT SAVED` says why.
- Settings > Teams: `App (client) ID`, `Tenant` and `Relay URL`, typed in place (`r` clears one), so Teams can be set up without `chatcli teams setup`. They are checked as the command checks them and saved to `config.json`. Replacing an ID while signed in asks first and signs you out of Teams: press Enter on the Teams tab to sign in with the new app. The demo shows them but never saves them.
- Palettes (`:settings` > Appearance > Palette): `lines` (bordered panels, the default), `blocks` (no borders, the chat window keeps the terminal background, the sidebar and message box are fixed lighter shades that do not change with focus), `minimal` (a top rule only) and `rounded`. Each panel (sidebar, messages, message box, popups) can override its outline (`none`, `rule`, `single`, `rounded`, `double`, `thick`) and fill, and the top bar and footer their fill. `NO_COLOR` turns shaded panels back into lines.
- Emoji picker placement (#74): `[layout] emoji_picker = "popup" | "box" | "inline"` (Settings > Layout > Emoji picker) sets where `Ctrl+E` opens. `popup` is the box in the middle (the default). `box` docks it between the conversation and the message box, as wide as the message box, and the conversation shrinks so its newest messages stay in view. `inline` is one row inside the message box under the draft: the search on the left (showing the category while empty), the emoji after it. Where there is no room for `box` or `inline`, the picker opens in the middle. The reaction picker always opens in the middle.
- Group chats show messages Discord style: an avatar on the left (initials in the person's colour), the name in that colour with the time beside it, and the text underneath. Messages from one person within five minutes share one name row, and a blank row separates people. 1:1 chats get the same name rows without avatars, set 2 columns in from the sidebar. `[layout] avatars = "groups" | "all" | "off"` (Settings > Layout > Avatars); `off` keeps the one-line layout everywhere. A short conversation sits at the bottom of the pane, next to the message box.
- Profile photos over the initials avatars on terminals with Sixel, Kitty or iTerm2 graphics (other terminals, and `NO_COLOR`, keep initials). Teams asks for the new `User.ReadBasic.All` permission: sign in again after upgrading. WhatsApp looks photos up slowly (10 a minute, once per person per run) and signing out deletes them. Photos are cached for 7 days. `[layout] photos = false` (Settings > Layout > Photos) and `[teams] photos = false` (Settings > Teams > Profile photos) turn them off.
- Key bindings page (`:keys`): change any key by pressing the new one, swap on a clash, remove, and reset one or all. `/` filters it by action, name, key or context. Saved to `[keys]` in `settings.toml`.
- `Ctrl+C` and `Esc` are ordinary keys: a context can bind `Ctrl+C` to something else and `quit` can move to another key. chatcli checks instead that some key quits from every context and that help, popups and `y/n` questions keep a key that backs out; the keys page refuses a change that breaks this, and `settings.toml` falls back to `Ctrl+C` or `Esc` there with a notice. Capturing a key on the keys page takes every key, `Esc` and `Backspace` included. The header shows the key that quits.
- Key bindings page: several keys per action. `a` adds a key and keeps the others, `d` chooses one of the action's keys with `Left` / `Right` and deletes it. A key another action of the same context holds is refused and named; one that overlaps an `Everywhere` key or a two-key sequence asks first.
- Guided tour: `chatcli --demo --tour` (or `:tour` in the demo) plays 26 captioned steps over the demo data. `Space` pauses, `n` skips a step, `Esc` ends it. The demo and the tour run on a temporary copy of the settings and never write your real `settings.toml`.

### Changed

- Search no longer stalls typing: queries run in the background (`Searching...` shows until the hits come). A one-letter query, which matches nearly every message, was the slow keystroke on a big store. The first search after start no longer waits on the disk either: the index is read into the OS cache a few seconds after chatcli starts.
- Every popup (help, commands, search, the emoji picker, the `:shortcode` / `@mention` list, the file list, the sign-in panel) is drawn by one component, so they look and behave alike. Help, commands and search hide the screen behind them; the others keep it in view around them. The same search row, the same "no match" note on the list's first row (the emoji picker and search showed it elsewhere), the same full-width highlight on the chosen row (the file list highlighted only the name), the same hint style for the empty search row (the command bar was dimmer), and one "Terminal too small for ..." message.
- Tabs: signed-in networks come first and the ones waiting for a sign-in after, so a WhatsApp-only setup starts with WhatsApp in front; `Alt+1` / `Alt+2` follow the order shown. chatcli starts on the tab you used last (kept in the local store).
- `:` opens the command bar and `/` filters the chat list. In the message box, `:word` runs a command only when `Enter` takes it from the list (a space or `Esc` first sends it as text); a message that starts with `/` is plain text, so `//` escaping is gone.
- New default keys and chat flow, the same keys meaning the same thing everywhere. `Enter` (or `l`, `Right`) goes into a chat with its newest message selected, `i` goes to its message box; `Esc` steps back out: the message box to selection, selection (also `h`, `Left`) to the chat list, and on the list it clears the filter or closes the open chat. `j`/`k`, `g`/`G`, `H`/`L` (and `M` in selection) move in the chat list, message selection and help. In selection `c` edits and `x` or `d` deletes. `Ctrl+O` jumps back to where the selection was before the last big jump. With the newest message selected, new ones take the selection with them. `y` copies the selected message (the system clipboard, and the terminal through OSC 52, which also works over SSH). `?` helps from anywhere outside a text box. Removed: `q` (use `Ctrl+C` or `:quit`), `Tab` to accept in popups (use `Enter`), and the help's `q`, `?` and `F1` to close it (use `Esc`). `open_link` in the chat list keeps its action with no default key.
- Most default keys now live in `[keys.common]`, and `"key" = "unbound"` in a context's table stops a `common` key there.
- `settings.toml` is no longer read-only to chatcli: the settings screen writes it (see Added).
- WhatsApp read receipts are sent by default and can be turned off (`[whatsapp] send_read_receipts = false`).
- Toast notifications show the sender and message text by default (`[notifications] preview = "full"`). Set `"off"` to keep text out of toasts.
- An edited WhatsApp message no longer gets an `(edited)` text suffix: the message carries an edited flag. A deleted message has empty text and shows `[message deleted]`.
- Teams chats you hid in Teams are kept in the list as hidden (`H` shows them) instead of being dropped.
- `chatcli relay setup` stops with a message when the secrets already exist, instead of replacing them.
- `chatcli teams setup` with a different client or tenant ID signs you out of Teams when a sign-in is stored, because that sign-in belongs to the old app and would fail at its next refresh. Run `chatcli teams login` after it.
- Key matching is exact on modifiers (`Shift+Up` no longer acts as `Up`).
- Emoji, flags and CJK text are measured, cut and wrapped by grapheme cluster, so they are no longer split.
- `teams ...`, `relay setup`, `relay url` and `media clear` refuse to run while the full client is open, so a logout cannot race a token refresh.
- The store moves to schema version 2 (search index, reactions, attachments, chat flags) in one transaction. Back up `store.db` before the first start of this version if you want to be able to go back.

### Fixed

- Saving the Teams setup in the terminal app (settings screen) wrote back the whole `config.json` it had read when it started, so a `chatcli teams setup` or `relay setup` run in the meantime was undone. It now reads the file again and writes only the value you changed.
- `Enter` on a search hit (`Ctrl+F`) opened its chat in the message box at the newest message. It now selects the message that was found, reading it and the messages around it from the local store when it is far back; the newer ones load as you move or scroll down. In the chat you were already in, `Ctrl+O` goes back to where you were (#77).
- WhatsApp read and delivered marks are no longer stale after chatcli was closed or offline. A receipt that arrived before the message it was about (common while catching up on reconnect) was thrown away; it is now kept and applied when the message arrives (#83).
- Entering a chat whose messages had not loaded yet (`Enter`, `l` or `Right` straight after landing on it, or a chat never opened before) left you in the message box. The newest message is now selected when the messages arrive, unless you pressed a key, clicked or pasted in the meantime.
- An emoji that ends in an emoji-style selector (U+FE0F), such as ♻️ or ❤️, no longer pushes the rest of its row one column right or leaves stray characters behind when you switch chats or select a message. Ratatui is pinned to a git revision with the fix (ratatui#2721, ratatui#2686) until its next release.
- Auto-download no longer fetches your own sent pictures back (that includes ones you sent from your phone: press `v` for those). A completion list closed by a click stays closed. Settings: clicking a section ends the `/` filter, and turning Teams photos back on asks again for people missed while off. A photo answer that arrives after sign-out is dropped on WhatsApp as well as Teams. Auto-download fetches three pictures at a time instead of up to twenty together. An open completion list no longer hides the newest messages. Avatars count towards the cache size limit at once. NO_COLOR also removes the colour swatches on the Appearance page.
- A picture scrolling past the top or bottom edge of the conversation stays sharp, cut at the edge, instead of turning into blurry blocks until it is fully on screen again (Sixel, Kitty and iTerm2 terminals).
- No more screen flashes when switching tabs or chats or scrolling: a picture that moves or goes away now has only its own cells redrawn instead of the whole screen being cleared, and every frame is sent as one synchronized update (terminals without support ignore it).
- Linux on Wayland: the clipboard is the native Wayland one (wlroots compositors such as Hyprland and sway, and KDE), so `Alt+V` reads pictures and copied text reaches other apps. Through XWayland it did neither. Older GNOME, without the data-control protocol, still goes through XWayland.
- WhatsApp: chats read in chatcli are now marked read on the phone and on other linked devices (#66). WhatsApp files 1:1 chats under a hidden ID (LID) on accounts it has moved over, and the phone ignored read marks sent under the phone number. Pin, mute, hide and read receipts now use the same address. Sending in a chat also marks it read. Each read mark writes one line to the log naming the kind of address used; a refused one is logged as an error.
- Running `relay setup` twice no longer silently breaks live Teams with a 401.
- A Teams subscription that needs reauthorization is renewed with one request, never reauthorize plus renew.
- Teams catch-up sees messages that were edited or deleted while chatcli was off.
- Pending sends are kept when history arrives, and a chat is not marked read while it is not on screen.
- The sidebar keeps its wheel scroll when live updates arrive, and a send fails visibly when a backend is gone.
- Linking a different Teams or WhatsApp account no longer shows the previous account's cached chats.
- WhatsApp: messages dated years in the future no longer float a chat to the top of the list. Stored rows are repaired once at start, history sync re-times them from receipts, and a chat with no believable time sinks instead of taking the current time.
- WhatsApp: chats shown as "Unknown contact" get their contact name (saved from the address book, push names and history), and a chat known under both a LID and a phone number is one chat, not two.
- WhatsApp: a revoke or edit only applies when the sender wrote the message. Before, any group member could blank or rewrite anyone's message.
- WhatsApp downloads stop at the size limit while they run, whatever size the sender declared.
- Windows: a paste arrives as key presses, so several keys that arrive together are now one paste (it never sends). AltGr characters (`@`, euro sign, braces) type. `Ctrl+C` and every Ctrl shortcut work with Caps Lock on.
- Cached downloads carry the Windows Mark of the Web (Office opens them in Protected View). Linux and macOS: the data folder is mode 0700.
- `chatcli doctor` and `chatcli search` never upgrade the store. A pasted network path is text and is never probed.
- Teams: an edit keeps the @mentions of the message, and `@Al` no longer matches inside `@Alex Example`.
- Footer: a y/n question is bold, the footer keeps whole items (never `P...`), the newline hint is `Shift+Enter` where the terminal reports it (else `Ctrl+J`), and the chat list and message box show the help key.
- A skipped WhatsApp contact sync is logged as an error instead of "nothing failed".

## [0.1.0] - 2026-11-16

First release. Early: it works day to day, with rough edges.

### Added

- Full-screen terminal UI with one tab per network, a chat sidebar, a message pane and a composer. Mouse support, chat filter, unread counts, per-chat drafts, text status chips (LIVE, NOT LIVE, SIGN-IN NEEDED, SIGNING IN, SCAN QR, CONNECTING, ERROR).
- Microsoft Teams 1:1 and group chats through Microsoft Graph, with sign-in in the browser using PKCE (public client, no client secret).
- Live Teams messages through a self-hosted Cloudflare Worker relay that receives Graph change notifications and forwards ids only, over a WebSocket. Subscription upkeep, missed-notification catch-up and a NOT LIVE chip when live updates stop.
- WhatsApp direct and group chats as a linked device (QR sign-in), using whatsapp-rust.
- Local SQLite store for chats and messages, with secrets in Windows Credential Manager.
- Commands without the full screen: `chatcli teams setup|login|chats|messages|send|logout`, `chatcli relay setup|status`, `chatcli --version`.
- `chatcli --demo`: the full screen on fake data, with no accounts and no network.
- Log file that never holds tokens, secrets or message text, and a single-instance lock.

### Known limits

- Live Teams updates through the relay are the newest and least tested part. Without a relay, Teams works but is not live: press `r` to refresh.
- Windows 10 and 11 only.
- Text only: no media is downloaded or sent.
- Teams: work or school accounts only. No channels and no meeting chats.
- WhatsApp support is unofficial and can get an account suspended.
- `store.db` is plain, unencrypted SQLite.
- The executable is not code-signed.

[Unreleased]: https://github.com/Page011/chatCLI/compare/v0.2.0...HEAD
[0.2.0]: https://github.com/Page011/chatCLI/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/Page011/chatCLI/releases/tag/v0.1.0
