# Emoji and packs

termchat emoji are small pixel sprites written as text. They are not Unicode emoji and not image files. A sprite is a rectangular grid of at most 16×16 cells:

- `.` is transparent;
- `1` is the theme's text colour;
- `2` is the theme's accent colour;
- `3` is the theme's yellow;
- `4` is the theme's red.

The same sprite follows the theme on desktop and Android, nearest-neighbour, without smoothing. The terminal client does not draw pixels: it shows the exact reference such as `:smile:` or `:garden/leaf:`.

## References

A built-in sprite is written as `:name:`. A sprite from an installed pack is written as `:pack/name:`. Names use one to 32 lowercase ASCII letters, digits or underscores. Markdown code, code blocks, link labels and link addresses never turn references into sprites. An unknown reference stays exactly as text; nothing is downloaded or installed automatically.

If a message mentions a sprite from a pack you do not have, choose **Ask for pack** in the message menu. The request is an ordinary end-to-end encrypted text message, not a protocol feature. In a group it goes to the message's author in your direct chat, and only when they are your contact.

## Pack file format

A pack is a UTF-8 text file ending in `.emoji.txt`, at most 65,536 bytes, with a final newline. LF and CRLF both work; the canonical file uses LF. It holds one to 100 sprites. Example:

```text
termchat-emoji-pack 1
name: garden
author: a friend
version: 1

[berry]
..2..
.222.
23332
.222.
..2..

[leaf]
....2
..22.
.2.2.
2..2.
.22..
```

The header is exactly these four lines, in this order, with one space after each colon. The pack name is `[a-z0-9_]`, 1–32 characters. The author is a free public label of 1–120 UTF-8 bytes, not a personal-data field: put a nickname or project name there, not a real name, address, phone number or email. The version is 1–999999 without leading zeroes.

After the header comes one blank line, then the sprites. Each sprite is a `[name]` line and its rows, and one blank line separates sprites. Rows are rectangular, at most 16×16, use only `.1234`, and at least one cell is not `.`. Sprite names are unique inside a pack. Comments, extra fields, blank rows inside a sprite and blank lines at the end are rejected.

Check a file without installing or writing anything:

```sh
termchat pack check garden.emoji.txt
```

A valid file prints its metadata, canonical size and short hash. An invalid file prints the first precise reason and exits nonzero.

## Make your own pack

1. Create a text file whose name ends in `.emoji.txt`, for example `weather.emoji.txt`, in any plain-text editor. Save it as UTF-8.
2. Write the four header lines, one blank line, then the sprites. This pack has four sprites and uses all four colours:

```text
termchat-emoji-pack 1
name: weather
author: your nickname
version: 1

[sun]
....3....
.3.....3.
...333...
..3...3..
3.3...3.3
..3...3..
...333...
.3.....3.
....3....

[cloud]
.........
...111...
..1...11.
.1......1
1.......1
.1111111.

[drop]
...2...
..2.2..
.2...2.
2.....2
2..1..2
.2...2.
..222..

[hot]
.111.
.1.1.
.1.1.
.141.
.141.
14441
14441
.111.
```

3. Check it:

```sh
termchat pack check weather.emoji.txt
```

```text
valid emoji pack
name: weather
version: 1
sprites: 4
canonical size: 354 bytes
short hash: bdeed70c
```

A mistake is reported with its line. If one row of `cloud` has a column too few:

```text
invalid emoji pack
reason: line 23: grid rows are 8 columns, not 9
```

4. Install it on your own device (below), then write `:weather/sun:` in a message. Send the file to friends who should see the same sprites.

When you change a pack, raise `version`. A friend who adds the new file gets it beside the old one; they can delete the old one in emoji settings.

Tips: draw on a grid of 9 to 11 cells, keep one cell of space around the shape, and use `2`, `3` or `4` only for one accent. `1` follows the theme's text colour, so the sprite stays readable on light and dark themes.

## Installing, sharing and deleting

Packs travel only as ordinary end-to-end encrypted documents. There is no catalogue, no public pack server, no URL download and no automatic installation.

To install one:

- **Desktop:** click **Add pack** under a received `.emoji.txt` document. A file on disk: **Settings → Emoji → Add pack**, then pick the file.
- **Android:** tap **Add pack** under a received `.emoji.txt` document. A file on the phone: **Settings → Emoji → Add pack**, then pick the file.
- **Terminal:** pick the document with Shift+Up (or Ctrl+N) and press `p`. A file on disk: Ctrl+P, `s`, the emoji tab, **add pack from file**, then type the path.

To write an emoji, press the smile button at the end of the formatting bar or Ctrl+J. On the desktop and Android the picker floats over that button, five sprites in a row, and the chat stays usable while it is open. Each installed pack has its own tab, named after the pack; a name longer than eight characters is cut and ends in "…". On the desktop, typing in the picker's field searches every pack at once. In the terminal, type to search and press Enter. Installing the same canonical pack again changes nothing. A different pack with the same name installs beside it; references are resolved by the pack's hash, and ambiguous choices are marked in the picker.

**Forward** sends the canonical pack file into the current chat or group. **Save** writes the canonical file where you choose. **Delete** removes only the local copy. After deletion, old messages show textual references again.

A pack is checked when it is installed, before forwarding or saving, and whenever encrypted state is loaded. An invalid stored pack is kept for inspection and counts toward the storage limits, but it is not drawn, forwarded or saved; the notice offers Delete.

At most 16 packs and 256 KiB of canonical pack data are stored. One message draws at most 64 sprites, and one source line at most 8.

## A pack for a group

The main admin of a private group can attach one pack to it (ADR-069). Everyone in the group then sees that pack's sprites in the group's messages, and the group's picker has a tab for it, marked as the group's. Nothing else changes: a group without a pack looks exactly as before, and only the main admin ever sees the item.

- **Attach:** the group menu, **Group emoji pack** (desktop, Android, terminal: Ctrl+P, `j`), then one of your own packs. **Remove** takes it off. Changes are limited to one a minute.
- **Size:** a group pack is at most 16,000 bytes in its canonical form, about 50 sprites of 16×16 or 100 of 8×8. A larger pack is refused on your device before anything is sent; split it in two.
- **Names:** in that group, `:pack/name:` looks in the group's pack first; a sprite it lacks still comes from your own packs of that name. A sprite in the group's pack hides your own of the same name there. The same text shows as `:pack/name:` elsewhere.
- **Without your tap:** the group's pack is drawn without you installing it. It is not added to your packs, does not count toward the 16, and is erased when you leave the group. **Add to my packs** (the same group menu item; terminal: Ctrl+P, `x`) copies it into your own list; pressing it again changes nothing.
- **Limits:** the packs of all your groups together take at most 256 KiB; past that, a group shows its references as text and says so. A pack that fails the check is dropped with a short note and changes nothing.
- **New members** get the current pack from the main admin once, when they join; if the main admin is offline it comes later. Members on an older app see `:pack/name:` as text, and the main admin is told how many are known to be older.
- Changing the pack sends one message of up to 16 KiB to the group, so a relay sees a size burst; it cannot read it. The log of the group's moderation lists when the pack was attached or removed, and who did it.

## Style and copyright

The built-in set is original artwork drawn for termchat. Do not copy proprietary emoji sets, game sprites or other copyrighted artwork into packs. The built-in sprites follow the reactions: 1-pixel outlines on an 11×11 grid, open inside, one main colour and at most one accent. Small sprites read best with a clear silhouette and few details.
